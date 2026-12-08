import { describe, expect, it, beforeEach } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { buildCliCommand, setWindowsQuoting } from "./useCliEcho";
import { compressOps } from "../lib/opdefs/compress";
import { runArgs, type StagedItem } from "../lib/opdefs/types";
import { useCtrCompressStore } from "../stores/ctr-compress";

// The POSIX-quote expectations below must not depend on the host OS.
beforeEach(() => setWindowsQuoting(false));

describe("buildCliCommand", () => {
  it("orders global flags dry-run, then skip-space-check, ahead of the op path", () => {
    const payload = runArgs("hash", "game.iso", null, { skip_space_check: true, algo: "crc32" }, true, "t1");
    expect(buildCliCommand(payload)).toBe("rom-converto --dry-run --skip-space-check hash game.iso --algo crc32");
  });

  it("joins a list-kind flag with commas", () => {
    const payload = runArgs("chd.compress", "game.iso", "game.chd", { codecs: ["cdlz", "cdzl"] }, false, "t2");
    expect(buildCliCommand(payload)).toBe("rom-converto chd compress game.iso game.chd --codecs cdlz,cdzl");
  });

  it("emits options.inputs as positional args instead of the single input", () => {
    const payload = runArgs("nx.merge", "a.nsp", "merged.nsp", { inputs: ["a.nsp", "b.nsp"] }, false, "t3");
    expect(buildCliCommand(payload)).toBe("rom-converto nx merge a.nsp b.nsp --output merged.nsp");
  });

  it("echoes nx extract with inputs, a part flag and the output directory", () => {
    const payload = runArgs("nx.extract", "a.nsp", "dir", { inputs: ["a.nsp", "b.nsp"], romfs: true }, false, "t2x");
    expect(buildCliCommand(payload)).toBe("rom-converto nx extract a.nsp b.nsp --output-dir dir --romfs");
  });

  it("echoes the patch file between the ROM and output positionals", () => {
    const payload = runArgs(
      "patch.apply",
      "/r/Game.sfc",
      "/r/Hack v1.2.sfc",
      { patch_file: "/p/Hack v1.2.bps", on_conflict: "overwrite" },
      false,
      "t3patch",
    );
    expect(buildCliCommand(payload)).toBe(
      "rom-converto patch apply /r/Game.sfc '/p/Hack v1.2.bps' '/r/Hack v1.2.sfc' --on-conflict overwrite",
    );
  });

  it("routes an output_dir-kind op's output through --output-dir", () => {
    const payload = runArgs("nx.split", "merged.nsp", "out", {}, false, "t3b");
    expect(buildCliCommand(payload)).toBe("rom-converto nx split merged.nsp --output-dir out");
  });

  it("echoes nx decrypt-firmware with the output left to the runner", () => {
    const payload = runArgs(
      "nx.decrypt_firmware",
      "Firmware 23.0.1",
      null,
      { keys: "/k/prod.keys", output_dir: "/out", on_conflict: "overwrite" },
      false,
      "t3fw",
    );
    expect(buildCliCommand(payload)).toBe(
      "rom-converto nx decrypt-firmware 'Firmware 23.0.1' --keys /k/prod.keys --on-conflict overwrite --output-dir /out",
    );
  });

  it("routes an output_flag-kind op's output through --output", () => {
    const payload = runArgs("wup.compress", null, "out.wua", { level: 6, inputs: ["a.wud"] }, false, "t3c");
    expect(buildCliCommand(payload)).toBe("rom-converto wup compress a.wud --output out.wua --level 6");
  });

  it("emits on_conflict for overwrite and rename alike", () => {
    const overwrite = runArgs("chd.compress", "a.iso", "a.chd", { on_conflict: "overwrite" }, false, "t4");
    const rename = runArgs("chd.compress", "a.iso", "a.chd", { on_conflict: "rename" }, false, "t5");
    expect(buildCliCommand(overwrite)).toBe("rom-converto chd compress a.iso a.chd --on-conflict overwrite");
    expect(buildCliCommand(rename)).toBe("rom-converto chd compress a.iso a.chd --on-conflict rename");
  });

  it("suppresses the positional output when an output template is set", () => {
    const payload = runArgs("chd.compress", "a.iso", "a.chd", { output_template: "{title}.chd" }, false, "t6");
    expect(buildCliCommand(payload)).toBe("rom-converto chd compress a.iso --output-template '{title}.chd'");
  });

  it("echoes the PS3 decrypt toggle of chd compress", () => {
    const on = runArgs("chd.compress", "a.iso", "a.chd", { decrypt: true }, false, "t7d");
    const off = runArgs("chd.compress", "a.iso", "a.chd", { decrypt: false }, false, "t7e");
    expect(buildCliCommand(on)).toBe("rom-converto chd compress a.iso a.chd --decrypt");
    expect(buildCliCommand(off)).toBe("rom-converto chd compress a.iso a.chd");
  });

  it("echoes the Decrypt toggle of ctr compress from its store", () => {
    setActivePinia(createPinia());
    const def = compressOps.find((d) => d.storeId === "ctr-compress")!;
    const store = useCtrCompressStore();
    const item: StagedItem = { id: "t7f", path: "/roms/game.cia", name: "game.cia", size: 1024, outExt: "zcia" };
    expect(buildCliCommand(def.buildArgs(store, item, "t7f"))).not.toContain("--decrypt");
    store.decrypt = true;
    expect(buildCliCommand(def.buildArgs(store, item, "t7f"))).toContain("--decrypt");
  });

  it("emits a bool-kind flag only when true", () => {
    const payload = runArgs("dol.verify", "a.dol", null, { full: false }, false, "t7");
    expect(buildCliCommand(payload)).toBe("rom-converto dol verify a.dol");
  });

  it("single-quotes values with shell metacharacters, not only spaces", () => {
    const payload = runArgs(
      "nx.merge",
      "a.xci",
      "merged.xci",
      { inputs: ["a.xci"], format: "xci", keys: "C:\\Program Files\\keys\\prod.keys", skip_space_check: true },
      false,
      "t8",
    );
    expect(buildCliCommand(payload)).toBe(
      "rom-converto --skip-space-check nx merge a.xci --output merged.xci --format xci --keys 'C:\\Program Files\\keys\\prod.keys'",
    );
  });

  it("emits one flag per value for repeated-kind flags", () => {
    const payload = runArgs(
      "organize",
      "./library",
      null,
      { output_dir: "./sorted", filter_regex: ["(USA|Europe)", "Rev A"], patch: ["a.ips", "b.bps"] },
      false,
      "t12",
    );
    expect(buildCliCommand(payload)).toBe(
      "rom-converto organize ./library --filter-regex '(USA|Europe)' --filter-regex 'Rev A' --output-dir ./sorted --patch a.ips --patch b.bps",
    );
  });

  it("echoes the bare --remove-headers for an empty list and the = form for values", () => {
    const all = runArgs("organize", "./library", null, { output_dir: "./sorted", remove_headers: [] }, false, "t13");
    expect(buildCliCommand(all)).toBe("rom-converto organize ./library --output-dir ./sorted --remove-headers");
    const listed = runArgs(
      "organize",
      "./library",
      null,
      { output_dir: "./sorted", remove_headers: ["nes", "fds"] },
      false,
      "t13b",
    );
    expect(buildCliCommand(listed)).toBe("rom-converto organize ./library --output-dir ./sorted --remove-headers=nes,fds");
  });

  it("emits the = form for values that start with a dash", () => {
    const repeated = runArgs(
      "organize",
      "./library",
      null,
      { output_dir: "./sorted", filter_regex: ["-Beta"] },
      false,
      "t15",
    );
    expect(buildCliCommand(repeated)).toBe("rom-converto organize ./library --filter-regex=-Beta --output-dir ./sorted");
    const single = runArgs("organize", "./library", null, { output_dir: "./sorted", zip_exclude: "-*.bad" }, false, "t16");
    expect(buildCliCommand(single)).toBe("rom-converto organize ./library --output-dir ./sorted --zip-exclude='-*.bad'");
  });

  it("emits --report from reportFile, not from the options", () => {
    const payload = runArgs("chd.compress", "game.iso", "game.chd", {}, true, "t9", "report.json");
    expect(buildCliCommand(payload)).toBe(
      "rom-converto --dry-run chd compress game.iso game.chd --report report.json",
    );
  });

  it("unwraps object-shaped positional inputs", () => {
    const payload = runArgs(
      "wup.compress",
      null,
      "out.wua",
      {
        level: 6,
        inputs: [
          { path: "a.wud", format: "disc", key: null, key_path: null },
          { path: "b.app", format: null, key: "k.txt", key_path: null },
        ],
      },
      false,
      "t10",
    );
    expect(buildCliCommand(payload)).toBe("rom-converto wup compress a.wud b.app --output out.wua --level 6");
  });

  it("echoes --verify-after on a conversion only together with --delete-source", () => {
    const alone = runArgs("chd.compress", "game.iso", "game.chd", { verify_after: true }, false, "t12");
    expect(buildCliCommand(alone)).toBe("rom-converto chd compress game.iso game.chd");
    const gated = runArgs("chd.compress", "game.iso", "game.chd", { verify_after: true, delete_source: true }, false, "t13");
    expect(buildCliCommand(gated)).toBe("rom-converto chd compress game.iso game.chd --delete-source --verify-after");
  });

  it("returns an empty string for a payload without a request", () => {
    expect(buildCliCommand({ taskId: "t11" })).toBe("");
  });
});
