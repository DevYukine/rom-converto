const COMPRESS_MAP: Record<string, string> = {
  cia: "zcia",
  cci: "zcci",
  "3ds": "zcci",
  cxi: "zcxi",
  "3dsx": "z3dsx",
};

const DECOMPRESS_MAP: Record<string, string> = {
  zcia: "cia",
  zcci: "cci",
  zcxi: "cxi",
  z3dsx: "3dsx",
};

// Extensions the ops read or write. Once an archive wrapper is stripped the
// remaining name has no reliable extension, so only a trailing token from
// this list is treated as one; anything else stays part of the title
// ("10.000 Bullets (Europe)", "Super Mario Bros. U").
const IMAGE_EXTS = new Set([
  "3ds", "3dsx", "bcia", "bcci", "bcxi", "bin", "cci", "chd", "cia", "cso",
  "cue", "cxi", "dax", "dsi", "gba", "gcm", "gcz", "gdi", "iso", "m3u", "nds", "nsp", "nsz",
  "pbp", "pkg", "rvz", "wbfs", "wia", "wua", "wud", "wux", "x1z", "xci", "xcz", "xiso",
  "z3ds", "z3dsx", "zar", "zcia", "zcci", "zcxi", "zso",
]);

function getExt(path: string): string {
  const dot = path.lastIndexOf(".");
  if (dot === -1) return "";
  return path.slice(dot + 1).toLowerCase();
}

function knownExt(path: string): string {
  const ext = getExt(path);
  return IMAGE_EXTS.has(ext) ? ext : "";
}

function stemOf(path: string): string {
  if (knownExt(path)) return path.slice(0, path.lastIndexOf("."));
  return path.replace(/\.+$/, "");
}

function replaceExt(path: string, newExt: string): string {
  return `${stemOf(path)}.${newExt}`;
}

const ARCHIVE_EXTS = ["zip", "7z", "rar", "tar", "tgz", "gz"];

// True when the name carries an archive wrapper stripArchiveExt removes.
export function hasArchiveExt(name: string): boolean {
	return ARCHIVE_EXTS.includes(getExt(name));
}

// Archive wrappers are transparent inputs: the backend extracts the inner
// image, so a picked `game.zip` should derive output names as if it were
// `game`. A `.tar.gz` collapses both extensions.
export function stripArchiveExt(name: string): string {
  if (/\.tar\.gz$/i.test(name)) return name.slice(0, -7);
  if (!hasArchiveExt(name)) return name;
  const dot = name.lastIndexOf(".");
  return dot === -1 ? name : name.slice(0, dot);
}

export function basename(path: string): string {
  const norm = path.replace(/[\\/]+$/, "");
  const i = Math.max(norm.lastIndexOf("/"), norm.lastIndexOf("\\"));
  return i >= 0 ? norm.slice(i + 1) : norm;
}

export function dirName(path: string): string {
  const norm = path.replace(/[\\/]+$/, "");
  const i = Math.max(norm.lastIndexOf("/"), norm.lastIndexOf("\\"));
  // Keep root separators: a bare E: is drive-relative.
  const root = i === 0 || (i === 2 && norm[1] === ":");
  return i >= 0 ? norm.slice(0, root ? i + 1 : i) : "";
}

// Splits a path's filename into a shrinkable head and a fixed tail for
// middle-ellipsis display. The tail keeps the extension and trailing
// disambiguating tags (region, version) which are as identifying as the start.
export function splitFilenameForDisplay(path: string, tailLen = 12): [string, string] {
  const name = basename(path);
  if (name.length <= tailLen) return ["", name];
  return [name.slice(0, name.length - tailLen), name.slice(name.length - tailLen)];
}

// An empty `dir` is a deliberate no-op so the output stays next to its input,
// preserving the existing default for pages where no directory is chosen.
export function withOutputDir(derivedPath: string, dir: string): string {
  if (!dir) return derivedPath;
  const sep = dir.includes("\\") || derivedPath.includes("\\") ? "\\" : "/";
  const cleanDir = dir.replace(/[\\/]+$/, "");
  return `${cleanDir}${sep}${basename(derivedPath)}`;
}

export function deriveCompressedPath(input: string): string {
  input = stripArchiveExt(input);
  const ext = getExt(input);
  return replaceExt(input, COMPRESS_MAP[ext] ?? "z3ds");
}

export function deriveDecompressedPath(input: string): string {
  input = stripArchiveExt(input);
  const ext = getExt(input);
  return replaceExt(input, DECOMPRESS_MAP[ext] ?? "3ds");
}

export function deriveDecryptedPath(input: string, fallbackExt = "cia"): string {
  input = stripArchiveExt(input);
  return `${stemOf(input)}.decrypted.${knownExt(input) || fallbackExt}`;
}

export function deriveEncryptedPath(input: string): string {
  input = stripArchiveExt(input);
  return `${stemOf(input)}.encrypted.${knownExt(input) || "cia"}`;
}

export function deriveTrimmedPath(input: string): string {
  input = stripArchiveExt(input);
  return `${stemOf(input)}.trimmed.${knownExt(input) || "gba"}`;
}

export function deriveUntrimmedPath(input: string): string {
  input = stripArchiveExt(input);
  return `${stemOf(input)}.untrimmed.${knownExt(input) || "gba"}`;
}

const CONVERT_MAP: Record<string, string> = {
  cia: "3ds",
  "3ds": "cia",
  cci: "cia",
};

export function deriveConvertedPath(input: string): string {
  input = stripArchiveExt(input);
  const ext = getExt(input);
  return replaceExt(input, CONVERT_MAP[ext] ?? "out");
}

export function deriveGbaCiaPath(input: string): string {
  return replaceExt(stripArchiveExt(input), "cia");
}

export function deriveChdPath(input: string): string {
  return replaceExt(stripArchiveExt(input), "chd");
}

export function deriveCuePath(input: string): string {
  return replaceExt(stripArchiveExt(input), "cue");
}

// Strips a trailing "(Track N)" tag so the merged output never collides
// with one of the input bin files.
export function deriveMergedCuePath(input: string): string {
  input = stripArchiveExt(input);
  const stem = stemOf(input).replace(/\s*\(Track\s*\d+\)\s*$/i, "");
  return `${stem} (merged).cue`;
}

export function derivePatchedPath(input: string, patchFile: string): string {
  if (!patchFile || hasArchiveExt(input)) return "";
  const inputName = basename(input);
  const patchName = basename(patchFile);
  const patchDot = patchName.lastIndexOf(".");
  const stem = patchDot > 0 ? patchName.slice(0, patchDot) : patchName;
  const inputDot = inputName.lastIndexOf(".");
  const ext = inputDot > 0 ? inputName.slice(inputDot + 1) : "";
  const suffix = ext ? `.${ext}` : "";
  let name = `${stem}${suffix}`;
  if (name.toLowerCase() === inputName.toLowerCase()) name = `${stem} (patched)${suffix}`;
  return withOutputDir(name, dirName(input));
}

export function deriveCsoPath(input: string, format: "cso" | "zso"): string {
  return replaceExt(stripArchiveExt(input), format);
}

export function deriveRvzPath(input: string): string {
  return deriveDiscPath(input, "rvz");
}

export function deriveDiscIsoPath(input: string): string {
  return deriveDiscPath(input, "iso");
}

export function deriveDiscPath(input: string, format: "iso" | "wbfs" | "gcz" | "wia" | "rvz"): string {
  // Same rule as the runner: only the .nkit.iso and .nkit.gcz double extensions collapse.
  const base = stripArchiveExt(input);
  const stem = /\.nkit\.(iso|gcz)$/i.test(base) ? stemOf(base).slice(0, -5) : stemOf(base);
  return `${stem}.${format}`;
}

export function deriveNszPath(input: string): string {
  input = stripArchiveExt(input);
  const ext = getExt(input);
  if (ext === "xci") return replaceExt(input, "xcz");
  return replaceExt(input, "nsz");
}

export function deriveNspPath(input: string): string {
  input = stripArchiveExt(input);
  const ext = getExt(input);
  if (ext === "xcz") return replaceExt(input, "xci");
  return replaceExt(input, "nsp");
}

// Mirrors derive_decrypted_path in rom-converto-lib nintendo/nx/derive_paths.rs:
// NxEmu only scans .dnsp / .dxci, so the cartridge extension keeps a D variant.
export function deriveDnspPath(input: string): string {
  input = stripArchiveExt(input);
  const ext = getExt(input);
  if (ext === "xci") return replaceExt(input, "dxci");
  return replaceExt(input, "dnsp");
}

/// Derive a `.wua` output path from a title input. Strips a disc
/// image extension, then peels trailing parenthesised tags in the
/// preservation naming style so `Title (Region) (Langs) (Update)`
/// collapses to `Title`. Dots inside the title (`Super Mario Bros. U`)
/// are preserved; only real `.wud` / `.wux` extensions are stripped.
export function deriveWuaPath(input: string): string {
  input = stripArchiveExt(input);
  const trimmed = input.replace(/[\\/]+$/, "");
  const slash = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  const parent = slash >= 0 ? trimmed.slice(0, slash) : "";
  let base = slash >= 0 ? trimmed.slice(slash + 1) : trimmed;

  base = base.replace(/\.(wud|wux)$/i, "");

  while (true) {
    const next = base.replace(/\s*\([^()]*\)\s*$/, "");
    if (next === base) break;
    base = next;
  }
  base = base.trimEnd();

  const sep = input.includes("\\") ? "\\" : "/";
  return parent ? `${parent}${sep}${base}.wua` : `${base}.wua`;
}

export function deriveWupDiscPath(input: string, direction: "wux" | "wud"): string {
  return replaceExt(stripArchiveExt(input), direction);
}

export function deriveXisoPath(input: string): string {
  return replaceExt(stripArchiveExt(input), "xiso");
}

export function deriveZarPath(input: string): string {
  return replaceExt(stripArchiveExt(input), "zar");
}

// Mirrors `rom-converto nx merge`'s default output: the first input's stem
// plus " (Merged)" and the chosen container extension, beside that input.
export function deriveNxMergedPath(input: string, format: string): string {
  return `${stemOf(stripArchiveExt(input))} (Merged).${format}`;
}

// Mirrors `rom-converto nx split`'s default output directory.
export function deriveNxSplitDir(input: string): string {
  return `${stemOf(stripArchiveExt(input))}_split`;
}

// Mirrors `rom-converto nx extract`'s default output directory: the first
// input's stem, beside it.
export function deriveNxExtractDir(input: string): string {
  return stemOf(stripArchiveExt(input));
}

// Mirrors `rom-converto ctr bundle`'s default output: named after the main
// member (bcci for 3ds/cci/zcci, bcxi for cxi/zcxi), else after the first
// input with bcia when only CIA members are staged.
const CTR_MAIN_BUNDLE_EXT: Record<string, "bcci" | "bcxi"> = {
  "3ds": "bcci",
  cci: "bcci",
  zcci: "bcci",
  cxi: "bcxi",
  zcxi: "bcxi",
};

export function deriveCtrBundlePath(inputs: string[]): string {
  const main = inputs.find((p) => CTR_MAIN_BUNDLE_EXT[getExt(p)]);
  if (!main) return inputs[0] ? replaceExt(stripArchiveExt(inputs[0]), "bcia") : "";
  return replaceExt(stripArchiveExt(main), CTR_MAIN_BUNDLE_EXT[getExt(main)]!);
}

// Mirrors `rom-converto ctr unbundle`'s default output directory.
export function deriveCtrUnbundleDir(input: string): string {
  return `${stemOf(stripArchiveExt(input))}_unbundled`;
}

// The input is a dump folder, whose name holds dots that are not an extension.
export function deriveX1zPath(input: string): string {
  return `${input.replace(/[\\/]+$/, "")}.x1z`;
}

// Mirrors the CLI's name for the archive of a game folder, which keeps the
// whole folder name.
export function deriveFolderZarPath(input: string): string {
  return `${input.replace(/[\\/]+$/, "")}.zar`;
}

// Extract-to-directory ops (xbox, xenon, x1z, ps3, ps4, ps5) place output files under a sibling
// directory rather than deriving a single output file.
export function deriveExtractDir(input: string): string {
  return `${stemOf(stripArchiveExt(input))}_extracted`;
}

// Xbox 360 ISO -> GoD conversion writes a directory of container files
// rather than a single output file.
export function deriveGodDir(input: string): string {
  return `${stemOf(stripArchiveExt(input))}_god`;
}

// PS1 disc image -> EBOOT conversion writes one game folder per EBOOT into a
// sibling directory, matching the runner's default.
export function derivePbpDir(input: string): string {
  return `${stemOf(stripArchiveExt(input))}_psp`;
}
