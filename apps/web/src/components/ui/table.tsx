import { useState, type ReactNode } from "react";
import { downloadFile, toCsv } from "@/lib/csv";
import { Button } from "./button";

export interface Column<Row> {
  key: string;
  header: string;
  cell: (row: Row) => ReactNode;
  /** The value in the CSV download. Without it the column is left out of the CSV. */
  csv?: (row: Row) => string | number | null;
  align?: "left" | "right";
  /** Hide on narrow screens (below md, or below xl); the CSV still has it. */
  wide?: boolean | "xl";
  /** Only in the CSV download, not on screen. */
  csvOnly?: boolean;
  className?: string;
}

export function DataTable<Row>({
  columns,
  rows,
  rowKey,
  csvName,
  totals,
  csvAfter,
  empty,
  onRowClick,
  rowClassName,
  caption,
  stack = false,
  pageSize,
}: {
  columns: Column<Row>[];
  rows: Row[];
  rowKey: (row: Row) => string;
  /** File name of the CSV download, such as `token-entries-2026-09.csv`. */
  csvName?: string;
  /** A total row under a double rule: a label and values by column key. Also the last CSV row. */
  totals?: { label: string; values: Partial<Record<string, ReactNode>>; csv?: Partial<Record<string, string | number>> };
  /** Lines the CSV holds after the total, as a label and values by column key. */
  csvAfter?: { label: string; values: Partial<Record<string, string | number>> }[];
  empty?: ReactNode;
  onRowClick?: ((row: Row) => void) | undefined;
  rowClassName?: (row: Row) => string;
  caption?: string;
  /** On a phone, show each row as a card with the headers as labels, instead of scrolling sideways. */
  stack?: boolean;
  /** Show this many rows at a time, with Previous and Next under the table. The CSV still has every row. */
  pageSize?: number;
}) {
  const [page, setPage] = useState(0);
  const pages = pageSize ? Math.max(1, Math.ceil(rows.length / pageSize)) : 1;
  const current = Math.min(page, pages - 1);
  const shown = pageSize ? rows.slice(current * pageSize, (current + 1) * pageSize) : rows;
  const exportable = columns.filter((c) => c.csv);
  const download = () => {
    if (!csvName) return;
    const csv = toCsv(
      exportable.map((c) => c.header || c.key),
      [
        ...rows.map((row) => exportable.map((c) => c.csv?.(row) ?? null)),
        ...(totals ? [exportable.map((c, i) => (i === 0 ? totals.label : (totals.csv?.[c.key] ?? null)))] : []),
        ...(csvAfter ?? []).map((line) => exportable.map((c, i) => (i === 0 ? line.label : (line.values[c.key] ?? null)))),
      ],
    );
    downloadFile(csvName, csv);
  };
  const visible = columns.filter((c) => !c.csvOnly);
  const hide = (c: Column<Row>) => (c.wide === "xl" ? "hidden xl:table-cell" : c.wide ? "hidden md:table-cell" : "");
  // Stacked rows: blocks below sm, a table from sm up.
  const st = stack
    ? {
        table: "max-sm:block",
        head: "max-sm:hidden",
        body: "max-sm:block",
        row: "max-sm:block max-sm:py-2",
        cell: "max-sm:flex max-sm:px-4 max-sm:items-start max-sm:justify-between max-sm:gap-4 max-sm:py-1 max-sm:text-right max-sm:before:shrink-0 max-sm:before:pt-0.5 max-sm:before:text-left max-sm:before:text-caption max-sm:before:font-medium max-sm:before:text-muted max-sm:before:content-[attr(data-label)]",
      }
    : { table: "", head: "", body: "", row: "", cell: "" };
  return (
    <div>
      {csvName ? (
        <div className="tc-csv mb-2 flex justify-end">
          <Button size="sm" variant="ghost" onClick={download} disabled={!rows.length}>
            <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="M8 2v8m0 0L5 7m3 3l3-3M3 13h10" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" /></svg>
            Download CSV
          </Button>
        </div>
      ) : null}
      <div className="tc-table-wrap -mx-4 overflow-x-auto sm:mx-0">
        <table className={`w-full min-w-full border-collapse text-body ${st.table}`}>
          {caption ? <caption className="sr-only">{caption}</caption> : null}
          <thead className={st.head}>
            <tr className="border-b border-line">
              {visible.map((c) => (
                <th
                  key={c.key}
                  scope="col"
                  className={`h-9 whitespace-nowrap bg-hover/70 px-3 text-caption font-medium text-muted first:pl-4 last:pr-4 sm:first:pl-3 sm:last:pr-3 ${c.align === "right" ? "text-right" : "text-left"} ${hide(c)} ${c.className ?? ""}`}
                >
                  {c.header}
                </th>
              ))}
            </tr>
          </thead>
          <tbody className={st.body}>
            {rows.length === 0 ? (
              <tr>
                <td colSpan={visible.length} className="px-4 py-8 text-center text-body text-muted">
                  {empty ?? "Nothing here."}
                </td>
              </tr>
            ) : (
              shown.map((row) => (
                <tr
                  key={rowKey(row)}
                  onClick={onRowClick ? () => onRowClick(row) : undefined}
                  className={`border-b border-line last:border-b-0 align-middle ${st.row} ${onRowClick ? "cursor-pointer hover:bg-hover" : ""} ${rowClassName?.(row) ?? ""}`}
                >
                  {visible.map((c) => (
                    <td
                      key={c.key}
                      data-label={c.header}
                      className={`${c.wide ? "" : st.cell} ${stack ? "max-sm:empty:hidden" : ""} px-3 py-3 text-body first:pl-4 last:pr-4 sm:first:pl-3 sm:last:pr-3 ${c.align === "right" ? "num whitespace-nowrap" : ""} ${hide(c)} ${c.className ?? ""}`}
                    >
                      {c.cell(row)}
                    </td>
                  ))}
                </tr>
              ))
            )}
          </tbody>
          {totals && rows.length ? (
            <tfoot className={`border-t border-line-strong font-medium ${st.body}`}>
              <tr className={stack ? "max-sm:flex max-sm:items-baseline max-sm:justify-between max-sm:px-4 max-sm:py-3" : ""}>
                {visible.map((c, i) => {
                  // Stacked on a phone, a total row shows only the cells that have a total.
                  const empty = stack && i !== 0 && totals.values[c.key] === undefined;
                  return (
                    <td key={c.key} className={`${empty ? "max-sm:hidden" : ""} ${stack ? "max-sm:!p-0" : ""} whitespace-nowrap px-3 py-3 first:pl-4 last:pr-4 sm:first:pl-3 sm:last:pr-3 ${c.align === "right" ? "num" : ""} ${hide(c)}`}>
                      {i === 0 ? totals.label : totals.values[c.key]}
                    </td>
                  );
                })}
              </tr>
            </tfoot>
          ) : null}
        </table>
      </div>
      {pageSize && pages > 1 ? (
        <nav aria-label={`Pages of ${caption ?? "rows"}`} className="flex items-center justify-end gap-2 border-t border-line px-4 py-2 sm:px-3">
          <span className="num text-caption text-muted">{`${String(current * pageSize + 1)}–${String(Math.min(rows.length, (current + 1) * pageSize))} of ${String(rows.length)}`}</span>
          <Button size="sm" variant="ghost" disabled={current === 0} onClick={() => setPage(current - 1)}>Previous</Button>
          <Button size="sm" variant="ghost" disabled={current >= pages - 1} onClick={() => setPage(current + 1)}>Next</Button>
        </nav>
      ) : null}
    </div>
  );
}
