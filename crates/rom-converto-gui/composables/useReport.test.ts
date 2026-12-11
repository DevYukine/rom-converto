import { describe, expect, it } from "vitest";
import { totalsFrom } from "./useReport";
import type { ReportRecord } from "~/types";

function record(
  status: ReportRecord["status"],
  inputBytes: number,
  outputBytes: number,
): ReportRecord {
  return {
    input_path: "game.iso",
    output_path: "game.cso",
    operation: "cso.compress",
    status,
    input_bytes: inputBytes,
    output_bytes: outputBytes,
    ratio_pct: null,
    elapsed_ms: 0,
    error: null,
  };
}

describe("totalsFrom", () => {
  it("counts every row but sums bytes from ok rows only", () => {
    const totals = totalsFrom([
      record("ok", 2048, 1024),
      record("skipped", 4096, 0),
      record("failed", 8192, 0),
    ]);
    expect(totals).toMatchObject({
      total_files: 3,
      ok: 1,
      skipped: 1,
      failed: 1,
      total_input_bytes: 2048,
      total_output_bytes: 1024,
    });
  });
});
