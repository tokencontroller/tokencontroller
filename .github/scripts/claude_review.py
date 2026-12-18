"""Claude reviews every pull request and, when it is clean, switches GitHub's
auto merge on, so the pull request merges once every required check passes.

Run by the review job (.github/workflows/review.yml here, the "Claude review"
job in ci.yml in the public repo) around the anthropics/claude-code-action
step. The action signs in as the Claude GitHub App, and what the app does
counts like what a person does: GitHub starts workflows for it and runs the
merge queue's CI for it, which it never does for the workflow's own token. So
the review, not a workflow, switches auto merge on (Jan, 2026-10-29).

  before  Decides what runs and writes `mode=review|arm|none` and `verdict=`
          to GITHUB_OUTPUT. `review` reads the diff; `arm` only switches auto
          merge on, for a commit that was reviewed already, the label
          `review-waived`, a diff of only generated files or one too large
          to read; `none` for a draft, the label `hold`, a bug, or a review
          that said needs-jan. For `hold` and needs-jan an auto merge left
          on by an earlier commit is switched off, and the check fails
          when that is refused, so such a commit never merges on it.
  after   Reads the review's structured output, posts one summary comment
          on the pull request with a marker that carries the verdict, and
          exits 1 when the verdict is `bug`, or when it is needs-jan and
          auto merge from an earlier commit cannot be switched off.
  armed   Says whether auto merge is on, after the `arm` step.

The verdict is `bug` only for a defect Claude confirmed in the changed code:
wrong output, a crash, data loss or a security hole. `needs-jan` is a change
the owner has to say yes to; it blocks nothing (unless an earlier commit's auto merge cannot be
switched off, then the check fails), but auto merge stays off
until a thread with Jan's words switches it on. Everything else is `clean`,
with suggestions as inline comments that block nothing.
"""

import json
import os
import subprocess
import sys

REPO = os.environ["GITHUB_REPOSITORY"]
PR = os.environ["PR"]
SHA = os.environ["HEAD_SHA"]
MARKER = "<!-- claude-review sha={sha} verdict={verdict} -->"
MAX_DIFF = 250_000  # characters; roughly the limit of a careful read
VERDICTS = {"bug", "clean", "needs-jan"}
# Generated and vendored files are not reviewed.
EXCLUDED = (
    ":!**/pnpm-lock.yaml",
    ":!**/Cargo.lock",
    ":!**/package-lock.json",
    ":!**/*.snap",
    ":!**/*.min.js",
    ":!**/*.svg",
)


def gh(*args: str) -> str:
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True).stdout


def output(**values: str) -> None:
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as f:
        for key, value in values.items():
            f.write(f"{key}={value}\n")


def comments() -> list[dict]:
    pages = json.loads(gh("api", "--paginate", "--slurp", f"repos/{REPO}/issues/{PR}/comments?per_page=100"))
    return [c for page in pages for c in page]


def earlier_review() -> tuple[str | None, str]:
    """The verdict this commit was reviewed with already, and when it was posted."""
    prefix = MARKER.split("{verdict}")[0].format(sha=SHA)
    for comment in comments():
        body = comment.get("body") or ""
        start = body.find(prefix)
        if start >= 0:
            verdict = body[start + len(prefix):].split(" -->", 1)[0].strip()
            return verdict, comment.get("created_at") or ""
    return None, ""


def auto_merge_since() -> str | None:
    """When auto merge was switched on, or None when it is off."""
    view = json.loads(gh("pr", "view", PR, "--repo", REPO, "--json", "autoMergeRequest"))
    request = view.get("autoMergeRequest")
    if not request:
        return None
    return request.get("enabledAt") or ""


def auto_merge_on() -> bool:
    view = json.loads(gh("pr", "view", PR, "--repo", REPO, "--json", "autoMergeRequest"))
    return bool(view.get("autoMergeRequest"))


def arm(verdict: str) -> int:
    """Switch auto merge on, unless it is on already."""
    if auto_merge_on():
        print(f"Auto merge is on already ({verdict})")
        output(mode="none", verdict=verdict)
    else:
        print(f"Switching auto merge on ({verdict})")
        output(mode="arm", verdict=verdict)
    return 0


def keep_off(reason: str) -> int:
    """Make sure this commit cannot merge on an auto merge an earlier commit
    switched on. Auto merge stays on across pushes, so a commit reviewed
    needs-jan, or one pushed under the label hold, would otherwise merge as
    soon as its checks pass. Switch it off; when that is refused (the job's
    token may not), fail the check instead, which blocks the merge."""
    if not auto_merge_on():
        print(f"{reason}: auto merge stays off")
        return 0
    try:
        gh("pr", "merge", PR, "--repo", REPO, "--disable-auto")
    except subprocess.CalledProcessError as error:
        print(f"::error::{reason}, but auto merge is still on from an earlier commit and"
              f" switching it off failed ({error}). This check fails so the pull request"
              " cannot merge. Switch auto merge off, or add the label review-waived"
              " once Jan's words cover the change, then run this check again.")
        return 1
    if auto_merge_on():
        print(f"::error::{reason}, but auto merge is still on after switching it off."
              " This check fails so the pull request cannot merge.")
        return 1
    print(f"{reason}: auto merge switched off")
    return 0


def before() -> int:
    event = json.load(open(os.environ["GITHUB_EVENT_PATH"], encoding="utf-8"))
    pr = event["pull_request"]
    labels = {label["name"] for label in pr.get("labels", [])}
    if pr.get("draft"):
        print("Draft pull request: no review until it is ready")
        output(mode="none", verdict="")
        return 0
    if "hold" in labels:
        output(mode="none", verdict="")
        return keep_off("Label hold")
    if "review-waived" in labels:
        print("Label review-waived: the review does not block this pull request")
        return arm("waived")
    verdict, reviewed_at = earlier_review()
    if verdict == "bug":
        print("This commit was reviewed already: bug")
        output(mode="none", verdict=verdict)
        return 1
    if verdict == "needs-jan":
        output(mode="none", verdict=verdict)
        # Auto merge switched on after the needs-jan summary was posted is the
        # owning thread acting on Jan's words: leave it alone. Auto merge from
        # before it (an earlier commit's) must not merge this commit.
        since = auto_merge_since()
        if since and reviewed_at and since > reviewed_at:
            print("This commit was reviewed already: needs Jan; auto merge was switched on"
                  " after the review, so it stays on")
            return 0
        return keep_off("This commit was reviewed already: needs Jan")
    if verdict in {"clean", "skipped", "unfinished"}:
        print(f"This commit was reviewed already: {verdict}")
        return arm(verdict)
    # The checkout is shallow, so `git merge-base` finds nothing once main has
    # moved on, and a diff against main's tip makes main's newer commits look
    # like the pull request takes them out. GitHub knows the real merge base.
    base = pr["base"]["sha"]
    merge_base = gh(
        "api", f"repos/{REPO}/compare/{base}...{SHA}", "--jq", ".merge_base_commit.sha"
    ).strip()
    subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "origin", merge_base], check=True)
    diff = subprocess.run(
        ["git", "diff", "--no-color", merge_base, SHA, "--", ".", *EXCLUDED],
        check=True, capture_output=True, text=True,
    ).stdout
    if not diff.strip():
        print("Nothing to review after leaving out generated files")
        return arm("clean")
    if len(diff) > MAX_DIFF:
        print(f"Diff of {len(diff)} characters is too large for one review; not reviewed")
        post("skipped", f"The change is too large for one review ({len(diff):,} characters of diff). Not reviewed.", [])
        return arm("skipped")
    os.makedirs(".claude-review", exist_ok=True)
    with open(".claude-review/diff.patch", "w", encoding="utf-8") as f:
        f.write(diff)
    print(f"Reviewing {len(diff)} characters of diff since {merge_base[:7]}")
    output(mode="review", verdict="", merge_base=merge_base)
    return 0


def post(verdict: str, summary: str, bugs: list[dict]) -> None:
    short = SHA[:7]
    lines = [MARKER.format(sha=SHA, verdict=verdict)]
    if verdict == "bug":
        lines.append(f"**Claude review of {short}: a bug blocks the merge.** {summary}".rstrip())
        for bug in bugs:
            where = f"`{bug.get('file', '?')}`" + (f" line {bug['line']}" if bug.get("line") else "")
            lines.append(f"- {where}: {bug.get('title', '')}")
        lines.append("")
        lines.append("Push a fix for a new review. If the finding is wrong, add the label `review-waived`"
                     " and start the failed run again.")
    elif verdict == "clean":
        lines.append(f"**Claude review of {short}: no bug found.** {summary}".rstrip())
        if not auto_merge_on():
            lines.append("")
            lines.append("Auto merge did not switch on; the thread that owns this pull request switches it on.")
    elif verdict == "needs-jan":
        lines.append(f"**Claude review of {short}: this needs Jan.** {summary}".rstrip())
        lines.append("")
        lines.append("Auto merge stays off. The thread that owns this pull request switches it on when"
                     " Jan's words already cover this, and otherwise asks him in one sentence.")
    else:
        lines.append(f"**Claude review of {short}: {verdict}.** {summary}".rstrip())
    gh("api", f"repos/{REPO}/issues/{PR}/comments", "-f", "body=" + "\n".join(lines))


def failure_reason() -> str:
    """The API's or the action's own words for why no review came back."""
    path = os.environ.get("EXECUTION_FILE") or ""
    try:
        entries = json.load(open(path, encoding="utf-8"))
    except (OSError, ValueError):
        return "no result from the review step"
    for entry in entries if isinstance(entries, list) else []:
        if isinstance(entry, dict) and entry.get("type") == "result":
            if entry.get("is_error"):
                return str(entry.get("result") or "error")[:200]
            return "no structured verdict"
    return "no result from the review step"


def after() -> int:
    raw = os.environ.get("REVIEW_OUTPUT", "").strip()
    try:
        result = json.loads(raw) if raw else {}
    except json.JSONDecodeError:
        result = {}
    if not isinstance(result, dict) or result.get("verdict") not in VERDICTS:
        reason = failure_reason()
        print(f"The review returned no verdict ({reason}); see the run log. Not blocking the merge.")
        print(raw[:2000])
        post("unfinished", f"The review did not finish ({reason}), see the workflow run."
             " The merge is not blocked; a new run of this check switches auto merge on.", [])
        return 0
    verdict = result["verdict"]
    bugs = [b for b in result.get("bugs") or [] if isinstance(b, dict)]
    if verdict == "bug" and not bugs:
        bugs = [{"title": "see the inline comments"}]
    post(verdict, str(result.get("summary") or "").strip(), bugs)
    print(f"Verdict: {verdict}")
    if verdict == "needs-jan":
        return keep_off("Verdict needs-jan")
    return 1 if verdict == "bug" else 0


def armed() -> int:
    if auto_merge_on():
        print("Auto merge is on; GitHub merges once every required check passes")
    else:
        print("::warning::Auto merge is not on; see the arm step. A thread switches it on by hand.")
    return 0


if __name__ == "__main__":
    sys.exit({"before": before, "after": after, "armed": armed}[sys.argv[1]]())
