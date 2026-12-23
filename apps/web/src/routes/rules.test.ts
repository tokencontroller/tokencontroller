import { expect, test } from "vitest";
import { matchText, patternOf } from "./rules";

// Rules show what they match in words, never a regular expression made by clicking.
test("a rule made by clicking reads in words, a hand-written pattern as it is", () => {
  expect(matchText("organization.id", "(?i)^7f3c2a10")).toBe("Claude sign-in starts with 7f3c2a10 (any case)");
  expect(matchText("repository", patternOf("is", "acme/web-shop.git"))).toBe("repository is acme/web-shop.git");
  expect(matchText("branch", patternOf("starts", "review/"))).toBe("branch starts with review/");
  expect(matchText("working_directory", patternOf("contains", "acme"))).toBe("working_directory contains acme");
  expect(matchText("branch", "(?<key>KD-\\d+)")).toBe("branch ~ (?<key>KD-\\d+)");
  expect(matchText("branch", "^KD-\\d")).toBe("branch ~ ^KD-\\d");
  expect(matchText("branch", "^a.b$")).toBe("branch ~ ^a.b$");
  expect(matchText("branch", "^$")).toBe("branch ~ ^$");
});
