import { useMutation, useQuery } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import { api } from "@/api/endpoints";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { ErrorBox, Loading } from "@/components/ui/display";
import { FormError } from "@/components/ui/form";
import { DataTable } from "@/components/ui/table";
import { notify } from "@/components/ui/toast";
import { downloadFile, toCsv } from "@/lib/csv";
import { refreshAll } from "@/lib/queries";
import { FileDrop } from "./bills-upload";

// Docs: Collect > CSV import. Usage no agent reports, such as another tool's
// export or a spreadsheet, comes in as your own messages, one per row in the
// token entry schema's columns. The preview shows the rows it can read and
// the problem in each other row; a file with a problem saves nothing. Added
// on top of the service's two endpoints (onboarding rounds 3 to 9).

const columns = ["agent_harness", "provider", "model", "started_at", "ended_at", "tokens.input", "tokens.output", "tokens.cache_read", "summary", "feature", "tags.client"];

/** The columns with one example row, to fill in. */
function downloadTemplate(): void {
  downloadFile("usage.csv", toCsv(columns, [["claude-code", "anthropic", "claude-sonnet-4-5", "2026-03-18T09:12:00Z", "2026-03-18T09:40:00Z", "41200", "6100", "18200", "Fixed the cart total", "", "acme"]]));
}

export function ImportUsageDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }): ReactNode {
  const [file, setFile] = useState<File | null>(null);
  const preview = useQuery({
    queryKey: ["usage-csv-preview", file?.name, file?.size, file?.lastModified],
    enabled: file !== null,
    staleTime: Infinity,
    retry: false,
    queryFn: async () => {
      if (!file) throw new Error("Choose a file first.");
      const text = await file.text();
      return { text, read: await api.previewUsageCsv(text) };
    },
  });
  const read = preview.data?.read;
  const close = () => {
    onOpenChange(false);
    setFile(null);
  };
  const save = useMutation({
    mutationFn: () => {
      if (!preview.data) throw new Error("Choose a file first.");
      return api.importUsageCsv(preview.data.text);
    },
    onSuccess: async (stored) => {
      await refreshAll();
      const sessions = stored.token_entries.length;
      const messages = stored.token_entries.reduce((n, e) => n + e.messages, 0);
      notify(`${String(messages)} message${messages === 1 ? "" : "s"} imported`, `In ${String(sessions)} session${sessions === 1 ? "" : "s"}, yours to check under Check and submit.`);
      close();
    },
  });
  const ready = read ? read.ready : 0;
  return (
    <Dialog open={open} onOpenChange={(next) => (next ? onOpenChange(true) : close())} title="Import usage from CSV" description="Usage no agent reports, such as another tool's export, as your own messages: one row per message. What the file holds is shown before anything is saved." wide>
      <div className="grid gap-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <p className="max-w-prose text-small text-muted">
            Needs agent_harness, model, started_at and ended_at; counts go in tokens.input, tokens.output and other tokens.&lt;kind&gt; columns, tags in tags.&lt;name&gt;. <span className="whitespace-nowrap font-mono">tc export --csv</span> writes this format.
          </p>
          <Button size="sm" variant="ghost" onClick={downloadTemplate}>Download a template</Button>
        </div>
        <FileDrop file={file} onFile={setFile} />
        {preview.isFetching ? <Loading /> : null}
        {preview.error ? <ErrorBox error={preview.error} /> : null}
        {read ? (
          <p className="text-body">
            {`${String(ready)} ${ready === 1 ? "row" : "rows"} ready to import.`}
            {read.problems.length ? ` ${String(read.problems.length)} ${read.problems.length === 1 ? "row has" : "rows have"} a problem: fix the file and choose it again; nothing is saved until then.` : ""}
          </p>
        ) : null}
        {read?.problems.length ? (
          <DataTable
            caption="Rows with a problem"
            stack
            rows={read.problems}
            rowKey={(p) => String(p.line)}
            columns={[
              { key: "line", header: "Line", cell: (p) => <span className="num">{String(p.line)}</span> },
              { key: "problem", header: "Problem", cell: (p) => p.problem },
            ]}
          />
        ) : null}
        <FormError error={save.error} />
        <div className="flex flex-wrap items-center justify-end gap-2 border-t border-line pt-4">
          <Button variant="ghost" onClick={close}>Cancel</Button>
          <Button variant="primary" disabled={!read || ready === 0 || read.problems.length > 0 || save.isPending} onClick={() => save.mutate()}>
            {ready > 1 ? `Import ${String(ready)} rows` : "Import"}
          </Button>
        </div>
      </div>
    </Dialog>
  );
}
