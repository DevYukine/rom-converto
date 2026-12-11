import { invoke } from "~/lib/ipc";
import type { ReportRecord, ReportTotals } from "~/types";

// Synthesize a failed record for a file whose command threw, mirroring the
// CLI's `failed_record`: empty output, the input file size, and the error
// string. The lib still owns all report formatting; this only fills the fields
// the failing command could not return.
async function failedRecord(
  input: string,
  operation: string,
  error: string,
): Promise<ReportRecord> {
  let inputBytes = 0;
  try {
    inputBytes = await invoke<number>("cmd_file_size", { path: input });
  } catch {
    inputBytes = 0;
  }
  return {
    input_path: input,
    output_path: "",
    operation,
    status: "failed",
    input_bytes: inputBytes,
    output_bytes: 0,
    ratio_pct: null,
    elapsed_ms: 0,
    error,
  };
}

// Append a failed record for a batch item whose command threw. Pages call this
// from the batch error hook so the report keeps a row per processed file.
export async function pushFailedRecord(
  records: ReportRecord[],
  input: string,
  operation: string,
  error: string,
): Promise<void> {
  records.push(await failedRecord(input, operation, error));
}

export function totalsFrom(records: ReportRecord[]): ReportTotals {
  const totals: ReportTotals = {
    total_files: records.length,
    ok: 0,
    skipped: 0,
    failed: 0,
    total_input_bytes: 0,
    total_output_bytes: 0,
    elapsed_ms: 0,
  };
  for (const r of records) {
    if (r.status === "ok") {
      totals.ok++;
      totals.total_input_bytes += r.input_bytes;
      totals.total_output_bytes += r.output_bytes;
    } else if (r.status === "skipped") {
      totals.skipped++;
    } else {
      totals.failed++;
    }
    totals.elapsed_ms += r.elapsed_ms;
  }
  return totals;
}

export async function writeRunReport(path: string, records: ReportRecord[]): Promise<void> {
  await invoke("cmd_write_report", {
    path,
    payload: { records, totals: totalsFrom(records) },
  });
}
