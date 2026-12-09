# C ABI

`rom-converto-ffi` is the C ABI for hosts that embed rom-converto. Build it with:

```sh
cargo build --release -p rom-converto-ffi
```

The crate builds a `cdylib`: `rom_converto_ffi.dll` on Windows,
`librom_converto_ffi.so` on Linux and FreeBSD, and
`librom_converto_ffi.dylib` on macOS. Release archives include the library,
`include/rom_converto.h`, and `LICENSE`. Windows also includes
`rom_converto_ffi.dll.lib` for link time.

Archives are named `rom-converto-ffi-<target>`, as `.zip` on Windows and
`.tar.gz` elsewhere. The targets are `linux-x64`, `linux-arm7`, `linux-arm64`,
`freebsd-x64`, `windows-x64`, `macos-x64`, and `macos-arm64`. Each archive holds
one folder of the same name, with the header in `include/`. Add
`--no-default-features` to build without embedded keys; see
[Builds without embedded keys](development.md#builds-without-embedded-keys).

Include `rom_converto.h` and bind only its seven declared functions. ABI version
1 is reported by `rom_converto_version_json`; it also reports the library version,
the `rom-converto.run.v1` runner manifest, supported operations, and status codes.
Treat unknown JSON fields, status codes, and progress kinds as forward-compatible
extensions. ABI v1 is independent of the Rust package version and changes only
add optional data; existing declarations, required request fields, and meanings
remain the contract.

## Lifetime and calls

```c
RomConvertoContext *ctx = rom_converto_context_new();
char *response = NULL;
int32_t status = rom_converto_run_json(ctx, request_json, &response);
/* use response */
rom_converto_string_free(response);
rom_converto_context_free(ctx);
```

`request_json` is borrowed, NUL-terminated UTF-8. `response_json_out` may be
null when the response is not needed. A non-null response is owned
by the caller and must be released exactly once with `rom_converto_string_free`.
The string returned by `rom_converto_version_json` follows the same rule. Both
free functions accept null.

Use one context for one active `rom_converto_run_json` call. A second concurrent
run returns `ROM_CONVERTO_INVALID_ARGUMENT`; reuse the context only after the
first call returns. `rom_converto_context_cancel` is safe from another thread and
requests cancellation without waiting. `rom_converto_context_free` cancels and
waits for an active run.

## Progress callbacks

Register a callback before running:

```c
rom_converto_context_set_progress(ctx, on_progress, user_data);
```

The callback receives borrowed UTF-8 event JSON that is valid only for that call.
Copy it if it must outlive the callback. Keep the callback and `user_data` valid
until replacing or clearing the registration returns, or until the context is
freed. The callback can run on an implementation thread. It must not unwind
across the C boundary or call `rom_converto_context_set_progress` or
`rom_converto_context_free` for the same context.

Progress events currently use `start`, `advance`, `phase`, `warn`, and `finish`
kinds. `advance` also carries a cumulative `fraction` (0.0 to 1.0) when the total is known.

## JSON runner

Send a UTF-8 JSON request with an `operation`. Send
`"schema":"rom-converto.run.v1"` in production. The schema field is optional
for compatibility, but if supplied it must match. `op` and `command` are aliases
for `operation`.

```json
{
  "schema": "rom-converto.run.v1",
  "operation": "cso.compress",
  "input": "C:\\Games\\game.iso",
  "output": "C:\\Games\\game.cso",
  "options": { "on_conflict": "error" }
}
```

`rom_converto_version_json` is the source of truth for operation names and their
options: `runner_schema.operations` lists every name and alias, and
`runner_schema.common_options` the options shared across operations. Common
options include `on_conflict`, `recursive`, `output_dir`, `output_template`,
`max_depth`, `report`, `skip_space_check`, `verify_after`, `quick`,
`skip_probe`, `media_patch`, `title`, `dat`, `move_source`, `delete_source`,
`source_root`, and `playlists`. The key options are `keys` (`prod.keys`
for `nx` operations, a console key file for the rest, either one for `info`, `organize`
and `dat`), `key` (a disc key or disc key list), and
`seeddb` (a 3DS `seeddb.bin`). Each names one file and replaces the search; see
[Key files](keys.md). Outside `nx` and `nx2` operations, a readable `keys` file that holds no keys for the operation's console is ignored with a warning. `ps3.decrypt` with `skip_probe` and `delete_source`, or with `skip_probe`, `recursive`, and `key`, returns `invalid_argument`. `output` and
`options.output_template` cannot both be set. `dry_run: true` returns the plan
without writing files.

Request fields the runner reads from process state (a shared hash cache, a
frontend's default conflict policy) are not part of the JSON and cannot be
set through the C ABI.

### Operations

Operations added since the first ABI v1 release:

- `cue.to_iso`, `cue.to_cso`
- `ntr.encrypt`, `ntr.decrypt` (the original `nds.encrypt` and `nds.decrypt` ids still resolve as aliases)
- `dol.convert`, `rvl.convert`
- `nx.decrypt`, `nx.decrypt_firmware`, `nx.merge`, `nx.split`, `nx.extract`, `nx.pack`, `nx.unpack`, `nx.rebuild`
- `nx2.pack`, `nx2.unpack`, `nx2.verify`
- `ctr.bundle`, `ctr.unbundle`
- `patch.apply`
- `ps3.decrypt`
- `psp.to_iso`, `psp.extract`
- `psx.to_pbp`
- `vita.extract`
- `xbox.convert`, `xbox.extract`
- `wup.to_wux`, `wup.to_wud`, `wup.cdn_to_wua`
- `rvl.cdn_to_wad`
- `xenon.compress`, `xenon.convert`, `xenon.extract`, `xenon.verify`

#### `dol.convert` and `rvl.convert`

- `options.format` is `iso` (default), `gcz`, or `rvz`. `rvl.convert` also accepts `wbfs` and `wia`.
- Format-specific options:
  - `level`
  - `chunk_size` (RVZ)
  - `block_size` (GCZ, default 131072 bytes)
  - `compression` (WIA: `none`, `bzip2`, `lzma`, `lzma2`, default `lzma2`)
  - `skip_verify` (skip the integrity pass on GCZ, WIA, and NKit inputs)
- RVZ uses a Zstandard level. WIA uses 0 through 9 for LZMA/LZMA2 or 1 through 9 for bzip2, and ignores level for `none`.
- WIA is Wii-only and uses 2 MiB chunks.
- GCZ block size must be a power of two from 32 KiB through 2 MiB.
- Without `options.format`, an explicit output extension selects the target. Otherwise the default is ISO.
- A conflicting format and output extension returns `invalid_argument`.
- An input already in the target format returns a `skipped` record.
- NKit input is restored to a full image. NKit output is not supported.
- Both take the common output, conflict, recursive, depth, and report options.
- `dol.decompress` and `rvl.decompress` accept the same containers and integrity-skip option, but write ISO (or WBFS for Wii when `output` ends in `.wbfs`).

#### `nx` and `nx2` operations

- `nx.merge` takes its containers in `options.inputs` (the first names the record) and its format in `options.format` (`nsp`, default, or `xci`). Each input may be an archive holding an NSP or XCI.
- `nx.extract`:
  - Takes its containers (NSP, XCI, NSZ, XCZ, or an archive holding one) in `options.inputs`, the first naming the records.
  - Writes `<TITLE ID>/romfs` and `<TITLE ID>/exefs` under `output` or `options.output_dir`, defaulting to a directory named after the first input.
  - `options.romfs` and `options.exefs` select one filesystem. Neither or both writes both.
  - Also takes `options.keys`, `on_conflict`, and `skip_space_check`.
  - A dry run returns a `plans` list with one line per target directory and writes nothing.
- `nx.decrypt` writes a single output file, `<name>.dnsp` or `<name>.dxci`, and takes the same options as `nx.decompress`. It needs `prod.keys`, and the output loads only in NxEmu.
- `nx.decrypt_firmware` takes a firmware dump folder or `.zip` as `input` and writes one `<name>.dnsp` for NxEmu's firmware install. It takes `options.keys`, `output_dir`, `on_conflict`, and `skip_space_check`, and its `message` names the firmware version and NCA count.
- `nx.split`:
  - Writes into `output` or `options.output_dir`, defaulting to a `<name>_split` directory next to the input.
  - A plain single-title NSP is a `skipped` record: the request returns `ok` with no output, and the plan's warnings are logged first, so a key problem shows up instead of hiding behind the skip.
  - An archive holding one is staged before the title count is read, and its dry run plans a write.
  - A single-title XCI converts to one NSP.
- `nx.pack` and `nx2.pack`:
  - Write one `.nup` or `.nx`.
  - `options.format` (`nup` or `nx`) is required, and `level` is the zstd level 1 to 22 (default 3).
  - `nx.pack` takes several Switch 1 files in `options.inputs` (the first names the record) and needs `prod.keys` only for encrypted containers (DNSP, DXCI and RAW dumps need none).
  - `nx2.pack` takes one input.
  - Each refuses the other platform's content and writes nothing.
- `nx.unpack` and `nx2.unpack` write a RAW dump folder named after the input, next to it. `output` is that folder itself. `options.output_dir` is the parent that gets `<name>` under it, and an overwrite never touches its other files.
- `nx.rebuild` writes the `<name>.dnsp` or `<name>.dxci` files of a `.nx` into `output` or `options.output_dir`, defaulting to the input's folder.
- `nx.verify` also takes `.nup` and `.nx`. `nx2.verify` takes only those.

#### `ctr.bundle` and `ctr.unbundle`

- `ctr.bundle` takes its member ROM paths in `options.inputs` (the first names the record). An explicit `output` must end in the bundle extension the member set produces (`.bcci`, `.bcxi`, or `.bcia`).
- `ctr.unbundle` writes into `output` or `options.output_dir`, defaulting to a `<name>_unbundled` directory next to the input.

#### Directory-output operations

- Covers `nx.split`, `nx.extract`, `nx.unpack`, `nx2.unpack`, `nx.rebuild`, `ctr.unbundle`, `psp.extract`, `vita.extract`, `xbox.extract`, `xenon.extract`, `xenon.convert`, and `wup.decrypt`.
- They accept `on_conflict` `error`, `overwrite`, and `skip`. `rename` is refused when the output directory already holds files.
- `overwrite` replaces an existing file at the path and writes into a non-empty directory as it is. It refuses an output path that is the input itself, or an existing file inside a directory input, with `invalid_argument`.
- `overwrite_invalid` acts as `skip`.

#### `patch.apply`

- Takes the ROM in `input` and the patch in `options.patch_file`.
- `output`, `options.output_dir` and `options.output_template` are optional. Template tokens describe the ROM.
- The default output is `<patch stem>.<ROM extension>` beside the ROM, or `<patch stem> (patched).<ROM extension>` when that name equals the ROM's file name ignoring case.
- An archive input and an output path that is the ROM or the patch file are refused with `invalid_argument`.
- `on_conflict` applies.

#### `xenon.convert`

- Writes a Games on Demand container and returns `data` with `title_id`, `media_id`, `part_count`, and `total_bytes`.
- `options.title` cannot be combined with `options.recursive`.

#### `chd.migrate`

- Upgrades legacy CHDs to v5.
- Behaves like every other conversion: `output` names a single file, otherwise the output is `<name>.v5.chd` next to the input, re-rooted by `options.output_dir` or shaped by `options.output_template`.
- Recursive runs, per-file conflict policies, and reports all apply.

#### `psx.to_pbp`

- Input is a `.cue`, a CD-mode `.chd`, or an `.m3u` of either.
- Output is one game folder per EBOOT, written into `output` or `options.output_dir`, defaulting to `<INPUT>_psp` next to the input.
- An `output` (or `options.output_dir`) ending in `.pbp` that is not a folder is written as that one file instead. A set that needs one EBOOT per disc is then refused with `invalid_argument`.
- `options.disc_id` (such as `SLUS-99999`) sets the disc ID. It applies when `SYSTEM.CNF` names none and overrides the ID it names.
- `options.splash` (480x272), `options.icon0` (144x80), and `options.pic1` (480x272) take PNG or JPEG paths.
- `options.compression` is `deflate` (default) or `stored`.
- `on_conflict` applies to this game's EBOOT, not to an output folder:
  - `skip` keeps the existing EBOOT.
  - `error` refuses it.
  - `overwrite` replaces it.
  - `overwrite_invalid` acts as `skip`, since an EBOOT is not verified.
  - `rename` is refused with `invalid_argument`.

### Recursive runs

`options.recursive: true` walks `input` for the extensions the operation
handles (`ctr.cdn_to_cia`, `wup.cdn_to_wua`, and `rvl.cdn_to_wad` enumerate title directories instead) and processes
each file as its own child request. Archives (`zip`, `7z`, `rar`, `tar`,
`tar.gz`, `tgz`) are inputs too when the member picked by name order carries
one of those extensions; the record names the archive. A member with an
extension the operation does not scan can win that pick, which leaves such an
archive out. `options.output_dir` mirrors the source
tree under itself; for `nx.split` and `xenon.convert` it is the root under
which each child writes its own `<name>_split` or `<name>_god` directory,
whereas a non-recursive request treats it as the output directory itself.
When `input` is a single file, the request runs as a single-file request
instead of failing; `nx.split` and `xenon.convert` still name their output
directory the batch way (`<name>_split`, `<name>_god`, under `output_dir`
when set) unless `output` is set. Read-only operations (`hash` and the `*.verify` operations) skip
the free-space preflight and open archives as well. `chd.verify` with
`options.fix: true` rewrites the header SHA-1s only on a real run: under
`dry_run` it verifies read-only and never writes. `fix` rejects an archive
input (`invalid_arg`, "fix needs a plain .chd"), and a recursive fix run walks
plain files only, dry run or not.

A single `hash` of an archive returns the digests of the member inside it
when the archive holds a known image (any format `info` reads except `cue`
and `gdi`, plus `nca`, `ncz`, and `nkit`), and of the archive bytes
otherwise. A recursive `hash` walks every file under `input`, like the CLI,
and applies the same rule to each archive; an archive that cannot be listed
is hashed as raw bytes. Rows carry the walked path, not the member name.

A write operation leaves out an archive whose member also sits unpacked beside
it, in a folder named after the archive, or at the member's own path, in favor
of the plain file; this is logged and produces no record. A recursive run
reports an archive it cannot read as a `skipped` record for write operations
and a `failed` record for verify operations, with the reason in `error`.
An archive whose own name carries one of the walked extensions (for example
`game.iso.zip`) is a `failed` record in every run.

When two other children of a recursive run would write the same output (two
archives holding the same member name, a plain file and an archive member
that share an output, or names that differ only in case), the first one that
succeeds keeps the output and each later one is a `skipped` record naming it;
a plain file is decided before an archive. With `on_conflict: "overwrite"`, a
child whose output is another input of the run waits until that input's own
child has finished before replacing it; records follow that order. A walked input
is only replaced by an output with the same extension (`ctr decrypt -R -f`
regenerating `game.decrypted.cia` from `game.cia`); a conversion into another format
never overwrites a walked input and is skipped. A same-extension writer whose
destination input was never read is skipped too.
The check uses the mirrored path when `output_dir` is set. Other policies keep or verify an
existing output themselves. Names compare without regard to case, but
not to Unicode normalization. `on_conflict: "rename"` turns both checks off,
since each child gets its own output, and so does an `output_template`: the
rendered paths are not known in advance, and a collision between them follows
`on_conflict`.

A `*.migrate` request whose input is a zip, 7z, or tar archive reads the
member's header before staging it: `chd.migrate` fails on a v5 or newer CHD
and on a member that is not a CHD, and the other `*.migrate` operations fail
on a member that is not a legacy container, in a dry run too, instead of
extracting it. A RAR member cannot be read partially, so it is checked after
staging.

Under `on_conflict: "error"`, a child whose output already exists is not a
failure: the run stays `ok` with status 0, and that file's record is
`skipped` with the refusal in its `error` field. Any other child error is a
`failed` record and the run ends with `partial_failure` (or `failed` when
nothing succeeded).

### Responses

Responses include `schema`, `ok`, numeric `status`, string `code`, `message`,
and optional `details`, `totals`, `records`, `events`, and operation-specific
`data`. Show `message` to users; retain `details` and record errors for
diagnostics.

`message` is short and stable in shape: `Wrote <path>` for a conversion,
`Skipped existing <path>` for a conflict skip, `Dry run planned.` for a
single-file dry run, and for a batch either `<n> files completed (<ok> ok,
<skipped> skipped).` or `<failed> of <n> files failed.`

Every file that ran, was skipped, or was planned produces a record in
`records`, and `totals` sums them. A record's `operation` is the short verb of
the operation name (`compress` for `cso.compress`, `to-chd` for `cso.to_chd`)
with ` (dry run)` appended under `dry_run`. Dry-run records carry the planned
`output_path`, `status` `skipped` (with the reason in `error`) when the plan
keeps an existing output, `ok` otherwise, and `output_bytes` 0. Single-file
requests produce records too, so `options.report` writes a report for them.

`data` depends on the operation:

- A dry run returns a plan line (`operation`, `input`, `output`, `decision`,
  `media`, `missing_keys`) for every operation that writes one output,
  `wup.decrypt`, `wup.cdn_to_wua`, `rvl.cdn_to_wad`, `ctr.cdn_to_cia`, and `ctr.generate_cdn_ticket` included.
  Recursive dry runs return `{ "plans": [...] }`.
- A conversion returns `{ "comparison": { ... } }` with `input_bytes`,
  `output_bytes`, `ratio_pct`, `input_format`, and `output_format`. With
  `options.verify_after: true` it also carries `output_sha1` and a `verify`
  report (`ok`, `round_trip`, `message`); a cancel during that pass ends the
  run as `cancelled`.
- `hash` returns the digests; a recursive `hash` returns an array of
  `{ "path", "digests" }` rows.
- Verify, info, playlist, and `dat.*` operations return their own structures.

| Status | Code |
| ---: | --- |
| 0 | `ok` |
| 1 | `failed` |
| 2 | `invalid_argument` |
| 3 | `partial_failure` |
| 130 | `cancelled` |
| 255 | `internal_error` |

## CLI echo

`runner_schema.cli` maps every operation to its CLI spelling, for hosts that
show the equivalent command line: `ops` gives the subcommand path,
`flags` the flag for each option field (with `global` for flags parsed before
the subcommand and `kind` for how the value is passed), `op_flags` the option
fields each subcommand accepts, and `output` where each subcommand takes its
output path. Fields without a CLI equivalent are absent from `flags`.
