import { describe, expect, it } from "vitest";
import {
  deriveChdPath,
  deriveCompressedPath,
  deriveConvertedPath,
  deriveCsoPath,
  deriveCtrBundlePath,
  deriveCtrUnbundleDir,
  deriveCuePath,
  deriveDecryptedPath,
  deriveDiscIsoPath,
  deriveDiscPath,
  deriveDnspPath,
  deriveEncryptedPath,
  deriveGodDir,
  deriveTrimmedPath,
  deriveUntrimmedPath,
  deriveMergedCuePath,
  deriveNszPath,
  deriveNxMergedPath,
  deriveNxSplitDir,
  deriveNxExtractDir,
  derivePatchedPath,
  derivePbpDir,
  deriveRvzPath,
  deriveWuaPath,
  deriveWupDiscPath,
  deriveExtractDir,
  deriveX1zPath,
  dirName,
  stripArchiveExt,
} from "./useDerivedPath";

describe("directory names", () => {
  it.each([
    ["/game.chd", "/"],
    ["E:\\game.chd", "E:\\"],
    ["D:\\in\\X.chd", "D:\\in"],
    ["game.chd", ""],
  ])("finds the directory of %s", (path, expected) => {
    expect(dirName(path)).toBe(expected);
  });
});

// A stem containing dots must survive derivation intact once the archive
// extension is stripped; only a real image extension may be replaced.
const DOTTED = "F:\\roms\\10.000 Bullets (Europe) (En,Fr,De,Es,It)";

describe("archive inputs with dots in the title", () => {
  it("issue #10: converting a dotted zip name to chd keeps the full title", () => {
    expect(deriveChdPath("10.000 Bullets (Europe) (En,Fr,De,Es,It).zip")).toBe(
      "10.000 Bullets (Europe) (En,Fr,De,Es,It).chd",
    );
  });

  it("derives chd from a dotted zip name without truncating", () => {
    expect(deriveChdPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.chd`);
  });

  it("derives cso/cue/iso from dotted archive names without truncating", () => {
    expect(deriveCsoPath(`${DOTTED}.7z`, "cso")).toBe(`${DOTTED}.cso`);
    expect(deriveCuePath(`${DOTTED}.rar`)).toBe(`${DOTTED}.cue`);
    expect(deriveDiscIsoPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.iso`);
  });

  it("derives compressed/converted defaults without truncating", () => {
    expect(deriveCompressedPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.z3ds`);
    expect(deriveConvertedPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.out`);
    expect(deriveNszPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.nsz`);
    expect(deriveRvzPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.rvz`);
  });

  it("derives decrypted/encrypted names without truncating", () => {
    expect(deriveDecryptedPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.decrypted.cia`);
    expect(deriveEncryptedPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.encrypted.cia`);
  });

  it("keeps single-letter title tails (Super Mario Bros. U)", () => {
    const name = "D:/wiiu/Super Mario Bros. U";
    expect(deriveChdPath(`${name}.zip`)).toBe(`${name}.chd`);
  });
});

describe("plain image inputs keep extension replacement", () => {
  it("replaces a real image extension", () => {
    expect(deriveChdPath("game.iso")).toBe("game.chd");
    expect(deriveChdPath("game.cue")).toBe("game.chd");
    expect(deriveChdPath("game.gdi")).toBe("game.chd");
    expect(deriveCompressedPath("game.cia")).toBe("game.zcia");
    expect(deriveNszPath("game.xci")).toBe("game.xcz");
  });

  it("replaces the inner extension when the archive name carries one", () => {
    expect(deriveChdPath("game.iso.zip")).toBe("game.chd");
  });

  it("drops a bare trailing dot instead of doubling it", () => {
    expect(deriveChdPath("Game.")).toBe("Game.chd");
  });

  it("still replaces the extension of dotted names with a real extension", () => {
    expect(deriveChdPath(`${DOTTED}.iso`)).toBe(`${DOTTED}.chd`);
    expect(deriveDecryptedPath(`${DOTTED}.cia`)).toBe(`${DOTTED}.decrypted.cia`);
  });

  it("derives iso from an EBOOT.PBP without doubling the extension", () => {
    expect(deriveDiscIsoPath("EBOOT.PBP")).toBe("EBOOT.iso");
  });

  it("derives iso from a PSN pkg without doubling the extension", () => {
    expect(deriveDiscIsoPath("game.pkg")).toBe("game.iso");
  });

  it("derives decrypted/encrypted nds paths", () => {
    expect(deriveDecryptedPath("game.nds")).toBe("game.decrypted.nds");
    expect(deriveEncryptedPath("game.nds")).toBe("game.encrypted.nds");
  });

  it("derives trimmed/untrimmed names, through archives and dotted titles", () => {
    expect(deriveTrimmedPath("Game.gba.zip")).toBe("Game.trimmed.gba");
    expect(deriveUntrimmedPath("Game.gba.zip")).toBe("Game.untrimmed.gba");
    expect(deriveTrimmedPath(`${DOTTED}.dsi`)).toBe(`${DOTTED}.trimmed.dsi`);
    expect(deriveUntrimmedPath(`${DOTTED}.nds`)).toBe(`${DOTTED}.untrimmed.nds`);
  });

  it("derives nx decrypt output names for nsp and xci", () => {
    expect(deriveDnspPath("game.nsp")).toBe("game.dnsp");
    expect(deriveDnspPath("game.xci")).toBe("game.dxci");
    expect(deriveDnspPath("game.xci.zip")).toBe("game.dxci");
    expect(deriveDnspPath(`${DOTTED}.zip`)).toBe(`${DOTTED}.dnsp`);
  });
});

describe("disc format derivation", () => {
  it.each(["iso", "wbfs", "gcz", "wia", "rvz"] as const)("derives %s output", (format) => {
    expect(deriveDiscPath("game.rvz", format)).toBe(`game.${format}`);
    expect(deriveDiscPath(`${DOTTED}.zip`, format)).toBe(`${DOTTED}.${format}`);
  });

  it.each(["iso", "wbfs", "gcz", "wia", "rvz"] as const)("strips the NKit suffix for %s", (format) => {
    expect(deriveDiscPath("game.nkit.iso", format)).toBe(`game.${format}`);
    expect(deriveDiscPath("game.NKit.GCZ", format)).toBe(`game.${format}`);
    expect(deriveDiscPath(`${DOTTED}.nkit.iso.zip`, format)).toBe(`${DOTTED}.${format}`);
  });

  it("keeps existing disc and RVZ helpers consistent", () => {
    expect(deriveDiscIsoPath("game.nkit.gcz")).toBe("game.iso");
    expect(deriveRvzPath("game.nkit.iso")).toBe("game.rvz");
    expect(deriveDiscPath("game.nkit edition.iso", "wia")).toBe("game.nkit edition.wia");
  });
});

describe("merged cue derivation", () => {
  it("keeps dots in the stem while stripping the track tag", () => {
    expect(deriveMergedCuePath("10.000 Bullets (Track 1).cue")).toBe(
      "10.000 Bullets (merged).cue",
    );
  });
});

describe("patched ROM derivation", () => {
  it.each([
    ["Game.sfc", "Hack v1.2.bps", "Hack v1.2.sfc"],
    ["game.sfc", "GAME.ips", "GAME (patched).sfc"],
    ["rom", "fix.ips", "fix"],
    ["/roms/Game.sfc", "", ""],
    ["/roms/Game.zip", "/patches/fix.ips", ""],
    ["D:\\roms\\Game.sfc", "E:\\patches\\Hack v1.2.bps", "D:\\roms\\Hack v1.2.sfc"],
    ["/roms/Game.SFC", "/patches/fix.ips", "/roms/fix.SFC"],
  ])("derives the patched path for %s and %s", (input, patchFile, expected) => {
    expect(derivePatchedPath(input, patchFile)).toBe(expected);
  });
});

describe("wua derivation", () => {
  it("keeps dots inside the title", () => {
    expect(deriveWuaPath("D:\\wiiu\\Super Mario Bros. U (Europe)")).toBe(
      "D:\\wiiu\\Super Mario Bros. U.wua",
    );
  });
});

describe("wud/wux derivation", () => {
  it("replaces the image extension in both directions", () => {
    expect(deriveWupDiscPath("game.wud", "wux")).toBe("game.wux");
    expect(deriveWupDiscPath("game.wux", "wud")).toBe("game.wud");
  });

  it("derives from dotted archive names without truncating", () => {
    expect(deriveWupDiscPath(`${DOTTED}.zip`, "wux")).toBe(`${DOTTED}.wux`);
    expect(deriveWupDiscPath(`${DOTTED}.7z`, "wud")).toBe(`${DOTTED}.wud`);
  });
});

describe("god dir derivation", () => {
  it("appends _god to the stripped stem, keeping dots in the title", () => {
    expect(deriveGodDir(`${DOTTED}.zip`)).toBe(`${DOTTED}_god`);
    expect(deriveGodDir("game.iso")).toBe("game_god");
	});
});

describe("pbp dir derivation", () => {
  it("appends _psp to the stem of a cue, chd or playlist", () => {
    expect(derivePbpDir("/roms/Game (Disc 1).cue")).toBe("/roms/Game (Disc 1)_psp");
    expect(derivePbpDir("game.m3u")).toBe("game_psp");
    expect(derivePbpDir("/roms/game.cue.zip")).toBe("/roms/game_psp");
    expect(derivePbpDir("/roms/game.chd.7z")).toBe("/roms/game_psp");
	});
});

describe("nx merge and split derivation", () => {
  it("drops the input extension and keeps the merged name beside the input", () => {
    expect(deriveNxMergedPath("D:\\switch\\Game.nsp", "nsp")).toBe(
      "D:\\switch\\Game (Merged).nsp",
    );
    expect(deriveNxSplitDir("D:\\switch\\Game.xci")).toBe(
      "D:\\switch\\Game_split",
    );
  });

  it("derives the extract directory from the first input's stem", () => {
    expect(deriveNxExtractDir("D:\\switch\\Game.nsp")).toBe("D:\\switch\\Game");
    expect(deriveNxExtractDir("/roms/Game [0100][v0].xci")).toBe("/roms/Game [0100][v0]");
    expect(deriveNxExtractDir("Game.nsp.zip")).toBe("Game");
    expect(deriveNxExtractDir(`${DOTTED}.zip`)).toBe(DOTTED);
  });

  it("takes the container extension from the chosen format", () => {
    expect(deriveNxMergedPath("Game.nsp", "xci")).toBe("Game (Merged).xci");
  });

  it("strips an archive wrapper without truncating a dotted title", () => {
    expect(deriveNxMergedPath(`${DOTTED}.zip`, "nsp")).toBe(
      `${DOTTED} (Merged).nsp`,
    );
    expect(deriveNxSplitDir(`${DOTTED}.zip`)).toBe(`${DOTTED}_split`);
  });
});

describe("ctr bundle and unbundle derivation", () => {
  it("names the bundle after the main member, not the first input", () => {
    expect(deriveCtrBundlePath(["D:\\3ds\\Update.cia", "D:\\3ds\\Game.cci"])).toBe(
      "D:\\3ds\\Game.bcci",
    );
    expect(deriveCtrBundlePath(["D:\\3ds\\Game.cxi", "D:\\3ds\\Update.cia"])).toBe(
      "D:\\3ds\\Game.bcxi",
    );
    expect(deriveCtrBundlePath(["D:\\3ds\\Update.cia", "D:\\3ds\\DLC.cia"])).toBe(
      "D:\\3ds\\Update.bcia",
    );
  });

  it("returns no bundle path for empty inputs", () => {
    expect(deriveCtrBundlePath([])).toBe("");
  });

  it("appends _unbundled to the stripped stem", () => {
    expect(deriveCtrUnbundleDir("D:\\3ds\\Game.bcci")).toBe("D:\\3ds\\Game_unbundled");
    expect(deriveCtrUnbundleDir(`${DOTTED}.zip`)).toBe(`${DOTTED}_unbundled`);
  });
});

describe("stripArchiveExt", () => {
  it("strips single and double archive extensions", () => {
    expect(stripArchiveExt("game.zip")).toBe("game");
    expect(stripArchiveExt("game.tar.gz")).toBe("game");
    expect(stripArchiveExt("game.iso")).toBe("game.iso");
  });
});

describe("x1z names", () => {
  const dump = "Racer_1.0.0.20_x64__zjr0dfhgjwvde";

  it.each([
    [`/dumps/${dump}`, `/dumps/${dump}.x1z`],
    [`/dumps/${dump}/`, `/dumps/${dump}.x1z`],
    [`D:\\dumps\\${dump}\\`, `D:\\dumps\\${dump}.x1z`],
  ])("keeps the whole folder name of %s", (input, expected) => {
    expect(deriveX1zPath(input)).toBe(expected);
  });

  it("strips only .x1z from a dotted name when extracting", () => {
    expect(deriveExtractDir(`/roms/${dump}.x1z`)).toBe(`/roms/${dump}_extracted`);
  });
});
