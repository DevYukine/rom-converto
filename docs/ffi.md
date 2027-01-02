# C ABI

`rom-converto-ffi` is the C ABI for hosts that embed rom-converto. Build it with:

```sh
cargo build --release -p rom-converto-ffi
```

The crate builds a `cdylib`:

| Platform | Library |
|---|---|
| Windows | `rom_converto_ffi.dll` |
| Linux and FreeBSD | `librom_converto_ffi.so` |
| macOS | `librom_converto_ffi.dylib` |

Release archives hold the library, `include/rom_converto.h`, and `LICENSE`. Windows also includes `rom_converto_ffi.dll.lib` for link time.

Archives are named `rom-converto-ffi-<target>`. They are `.zip` on Windows and `.tar.gz` elsewhere. The targets are `linux-x64`, `linux-arm7`, `linux-arm64`, `freebsd-x64`, `windows-x64`, `macos-x64`, and `macos-arm64`. Each archive holds one folder of the same name, with the header in `include/`.

Add `--no-default-features` to build without embedded keys. See [Builds without embedded keys](development.md#builds-without-embedded-keys).

## ABI contract

Include `rom_converto.h` and bind only its seven declared functions.

- `rom_converto_version_json` reports ABI version 1. It also reports the library version, the `rom-converto.run.v1` runner manifest, the supported operations, and the status codes.
- ABI v1 is independent of the Rust package version.
- Changes to v1 only add optional data. Existing declarations, required request fields, and meanings stay the contract.
- Treat unknown JSON fields, status codes, and progress kinds as forward-compatible extensions.

## Lifetime and calls

```c
RomConvertoContext *ctx = rom_converto_context_new();
char *response = NULL;
int32_t status = rom_converto_run_json(ctx, request_json, &response);
/* use response */
rom_converto_string_free(response);
rom_converto_context_free(ctx);
```

- `request_json` is borrowed, NUL-terminated UTF-8.
- `response_json_out` may be null when you do not need the response.
- The caller owns a non-null response. Release it exactly once with `rom_converto_string_free`.
- The string from `rom_converto_version_json` follows the same rule.
- Both free functions accept null.

Context rules:

- Use one context for one active `rom_converto_run_json` call.
- A second concurrent run returns `ROM_CONVERTO_INVALID_ARGUMENT`. Reuse the context only after the first call returns.
- `rom_converto_context_cancel` is safe from another thread. It requests cancellation and does not wait.
- `rom_converto_context_free` cancels and waits for an active run.

## Progress callbacks

Register a callback before you run:

```c
rom_converto_context_set_progress(ctx, on_progress, user_data);
```

- The callback receives borrowed UTF-8 event JSON. It is valid only during that call. Copy it to keep it.
- Keep the callback and `user_data` valid until replacing or clearing the registration returns, or until the context is freed.
- The callback can run on an implementation thread.
- The callback must not unwind across the C boundary.
- The callback must not call `rom_converto_context_set_progress` or `rom_converto_context_free` for the same context.

Progress events use the kinds `start`, `advance`, `phase`, `warn`, and `finish`. `advance` also carries a cumulative `fraction` (0.0 to 1.0) when the total is known.

## JSON runner

Send a UTF-8 JSON request with an `operation`.

- `op` and `command` are aliases for `operation`.
- Send `"schema":"rom-converto.run.v1"` in production. The field is optional for compatibility, but a supplied value must match.

```json
{
  "schema": "rom-converto.run.v1",
  "operation": "cso.compress",
  "input": "C:\\Games\\game.iso",
  "output": "C:\\Games\\game.cso",
  "options": { "on_conflict": "error" }
}
```

`rom_converto_version_json` is the source of truth for operation names and options. `runner_schema.operations` lists every name and alias. `runner_schema.common_options` lists the options shared across operations. They include:

`on_conflict`, `recursive`, `output_dir`, `output_template`, `max_depth`, `report`, `skip_space_check`, `verify_after`, `quick`, `skip_probe`, `media_patch`, `title`, `dat`, `move_source`, `delete_source`, `source_root`, and `playlists`.

Key options each name one file and replace the search. See [Key files](keys.md).

| Option | Value |
|---|---|
| `keys` | `prod.keys` for `nx` operations. A console key file for the rest. Either one for `info`, `organize`, and `dat`. |
| `key` | A disc key or a disc key list. |
| `seeddb` | A 3DS `seeddb.bin`. |

Request rules:

- Outside `nx` and `nx2` operations, a readable `keys` file with no keys for the operation's console is ignored with a warning.
- `output` and `options.output_template` cannot both be set.
- `ps3.decrypt` returns `invalid_argument` with `skip_probe` and `delete_source`, or with `skip_probe`, `recursive`, and `key`.
- `dry_run: true` returns the plan without writing files.
- Some request fields come from process state: a shared hash cache and a frontend's default conflict policy. They are not part of the JSON, so the C ABI cannot set them.

### Operations

Operations added since the first ABI v1 release:

- `cue.to_iso`, `cue.to_cso`
- `ntr.encrypt`, `ntr.decrypt` (the original `nds.encrypt` and `nds.decrypt` ids still resolve as aliases)
- `dol.convert`, `rvl.convert`
- `nx.decrypt`, `nx.decrypt_firmware`, `nx.merge`, `nx.split`, `nx.extract`, `nx.pack`, `nx.unpack`, `nx.rebuild`
- `nx2.pack`, `nx2.unpack`, `nx2.verify`
- `ctr.bundle`, `ctr.unbundle`
- `ctr.gba_to_cia`
- `patch.apply`
- `trim`, `untrim`
- `ps3.decrypt`, `ps3.compress`, `ps3.extract`, `ps3.verify`
- `psp.to_iso`, `psp.extract`
- `psx.to_pbp`
- `vita.extract`
- `ps4.to_zar`, `ps4.extract`, `ps4.verify`
- `ps5.compress`, `ps5.extract`, `ps5.verify`
- `xbox.convert`, `xbox.extract`
- `wup.to_wux`, `wup.to_wud`, `wup.cdn_to_wua`
- `rvl.cdn_to_wad`
- `xenon.compress`, `xenon.convert`, `xenon.extract`, `xenon.verify`
- `x1z.compress`, `x1z.extract`, `x1z.verify`

#### `dol.convert` and `rvl.convert`

- `options.format` is `iso` (default), `gcz`, or `rvz`. `rvl.convert` also accepts `wbfs` and `wia`.
- Format-specific options:
  - `level`
  - `chunk_size` (RVZ)
  - `block_size` (GCZ, default 131072 bytes)
  - `compression` (WIA: `none`, `bzip2`, `lzma`, `lzma2`, default `lzma2`)
  - `skip_verify` (skip the integrity pass on GCZ, WIA, and NKit inputs)
- `options.remove_partitions` is a list of `update` and `channel`. The output leaves these partitions out. It works for `rvl.convert` only. Another name, or a value on `dol.convert`, returns `invalid_argument`.
- RVZ uses a Zstandard level. WIA uses 0 through 9 for LZMA/LZMA2 or 1 through 9 for bzip2, and ignores level for `none`.
- WIA is Wii-only and uses 2 MiB chunks.
- GCZ block size must be a power of two from 32 KiB through 2 MiB.
- Without `options.format`, an explicit output extension selects the target. Otherwise the default is ISO.
- A conflicting format and output extension returns `invalid_argument`.
- An input already in the target format returns a `skipped` record, unless `output`, a format-specific encoding option, or `remove_partitions` is set.
- NKit input is restored to a full image. NKit output is not supported.
- Both take the common output, conflict, recursive, depth, and report options.
- `dol.decompress` and `rvl.decompress` accept the same containers and integrity-skip option. They write ISO, or WBFS for Wii when `output` ends in `.wbfs`.

#### `nx` and `nx2` operations

- `nx.merge` takes its containers in `options.inputs`. The first names the record. The format is `options.format` (`nsp`, default, or `xci`). Each input may be an archive holding an NSP or XCI.
- `nx.extract`:
  - Takes its containers (NSP, XCI, NSZ, XCZ, or an archive holding one) in `options.inputs`. The first names the records.
  - Writes `<TITLE ID>/romfs` and `<TITLE ID>/exefs` under `output` or `options.output_dir`. The default is a directory named after the first input.
  - `options.romfs` and `options.exefs` select one filesystem. Neither or both writes both.
  - Also takes `options.keys`, `on_conflict`, and `skip_space_check`.
  - A dry run returns a `plans` list with one line per target directory and writes nothing.
- `nx.decrypt` writes one output file, `<name>.dnsp` or `<name>.dxci`. It takes the same options as `nx.decompress` and needs `prod.keys`. The output loads only in NxEmu.
- `nx.decrypt_firmware`:
  - Takes a firmware dump folder or `.zip` as `input`.
  - Writes one `<name>.dnsp` for NxEmu's firmware install.
  - Takes `options.keys`, `output_dir`, `on_conflict`, and `skip_space_check`.
  - Its `message` names the firmware version and NCA count.
- `nx.split`:
  - Writes into `output` or `options.output_dir`. The default is a `<name>_split` directory next to the input.
  - A plain single-title NSP is a `skipped` record. The request returns `ok` with no output. The plan's warnings are logged first, so a key problem shows up instead of hiding behind the skip.
  - An archive holding one is staged before the title count is read. Its dry run plans a write.
  - A single-title XCI converts to one NSP.
- `nx.pack` and `nx2.pack`:
  - Write one `.nup` or `.nx`.
  - `options.format` (`nup` or `nx`) is required. `level` is the zstd level 1 to 22 (default 3).
  - `nx.pack` takes several Switch 1 files in `options.inputs` (the first names the record). It needs `prod.keys` only for encrypted containers. DNSP, DXCI and RAW dumps need none.
  - `nx2.pack` takes one input.
  - Each refuses the other platform's content and writes nothing.
- `nx.unpack` and `nx2.unpack` write a RAW dump folder named after the input, next to it.
  - `output` is that folder itself.
  - `options.output_dir` is the parent that gets `<name>` under it.
  - An overwrite never touches the other files in that parent folder.
- `nx.rebuild` writes the `<name>.dnsp` or `<name>.dxci` files of a `.nx` into `output` or `options.output_dir`. The default is the input's folder.
- `nx.verify` also takes `.nup` and `.nx`. `nx2.verify` takes only those.

#### `x1z` operations

- `x1z.compress` takes a dump folder in `input`. `options.level` is the zstd level 1 to 22 (default 19). `output` defaults to the folder name with `.x1z` appended. It also takes `options.output_dir`, `output_template`, `on_conflict`, `delete_source`, `verify_after`, and `skip_space_check`.
- `x1z.extract` takes an `.x1z` file or an archive holding one. It needs `output`, `options.output_dir`, or `options.output_template`.
- `x1z.verify` returns `files`, `blocks`, `logical_bytes`, and `content_id` in `data`. Damage fails the request.

#### `ctr.bundle` and `ctr.unbundle`

- `ctr.bundle` takes its member ROM paths in `options.inputs`. The first names the record. An explicit `output` must end in the bundle extension the member set produces (`.bcci`, `.bcxi`, or `.bcia`).
- `ctr.unbundle` writes into `output` or `options.output_dir`. The default is a `<name>_unbundled` directory next to the input.

#### `ctr.gba_to_cia`

- Takes a `.gba` and writes one `.cia`. The default output is the input name with a `.cia` extension.
- `options.save_type` is `none`, `eeprom-4k`, `eeprom-64k`, `sram`, `flash-512k`, or `flash-1m`. Unset detects it.
- `options.rtc` is `true` or `false`. Unset detects it. `true` needs a flash save type.
- `options.title` is the name the HOME Menu shows. It defaults to the input file name.
- `options.title_id` is 16 hex digits. Unset derives it from the ROM content. See [GBA titles](consoles/3ds-ds.md#gba-titles) for the range and the rules.
- `options.icon` (48x48) and `options.banner` (256x128) take PNG or JPEG paths.
- `options.title` and `options.title_id` cannot be combined with `options.recursive`.
- An unknown save type, a blank title, a malformed title ID, or `rtc` set to `true` with a `save_type` that is not flash returns `invalid_argument`, also under `dry_run`.

#### Directory-output operations

- Covers `nx.split`, `nx.extract`, `nx.unpack`, `nx2.unpack`, `nx.rebuild`, `ctr.unbundle`, `psp.extract`, `vita.extract`, `xbox.extract`, `xenon.extract`, `x1z.extract`, `xenon.convert`, `ps3.extract`, `ps4.extract`, `ps5.extract`, and `wup.decrypt`.
- They accept `on_conflict` `error`, `overwrite`, and `skip`. `rename` is refused when the output directory already holds files.
- `overwrite` replaces an existing file at the path and writes into a non-empty directory as it is. It refuses an output path that is the input itself, or an existing file inside a directory input, with `invalid_argument`.
- `overwrite_invalid` acts as `skip`.

#### `patch.apply`

- Takes the ROM in `input` and the patch in `options.patch_file`.
- `output`, `options.output_dir` and `options.output_template` are optional. Template tokens describe the ROM.
- The default output is `<patch stem>.<ROM extension>` beside the ROM. When that name equals the ROM's file name ignoring case, it is `<patch stem> (patched).<ROM extension>`.
- An archive input is refused with `invalid_argument`. So is an output path that is the ROM or the patch file.
- `on_conflict` applies.

#### `xenon.convert`

- Writes a Games on Demand container.
- Returns `data` with `title_id`, `media_id`, `part_count`, and `total_bytes`.
- `options.title` cannot be combined with `options.recursive`.

#### `chd.migrate`

- Upgrades legacy CHDs to v5.
- Behaves like every other conversion. `output` names a single file. Otherwise the output is `<name>.v5.chd` next to the input, re-rooted by `options.output_dir` or shaped by `options.output_template`.
- Recursive runs, per-file conflict policies, and reports all apply.

#### `psx.to_pbp`

- Input is a `.cue`, a CD-mode `.chd`, or an `.m3u` of either.
- Output is one game folder per EBOOT, written into `output` or `options.output_dir`. The default is `<INPUT>_psp` next to the input.
- An `output` (or `options.output_dir`) ending in `.pbp` that is not a folder is written as that one file instead. A set that needs one EBOOT per disc is then refused with `invalid_argument`.
- `options.disc_id` (such as `SLUS-99999`) sets the disc ID. It applies when `SYSTEM.CNF` names none, and it overrides the ID that file names.
- `options.splash` (480x272), `options.icon0` (144x80), and `options.pic1` (480x272) take PNG or JPEG paths.
- `options.compression` is `deflate` (default) or `stored`.
- `on_conflict` applies to this game's EBOOT, not to an output folder:
  - `skip` keeps the existing EBOOT.
  - `error` refuses it.
  - `overwrite` replaces it.
  - `overwrite_invalid` acts as `skip`, since an EBOOT is not verified.
  - `rename` is refused with `invalid_argument`.

### Recursive runs

`options.recursive: true` walks `input` for the extensions the operation handles. It processes each file as its own child request. `ctr.cdn_to_cia`, `wup.cdn_to_wua`, and `rvl.cdn_to_wad` enumerate title directories instead, and `ps3.compress` and `ps5.compress` find the game folders of their console at any depth.

Input rules:

- Archives (`zip`, `7z`, `rar`, `tar`, `tar.gz`, `tgz`) are inputs too. The member picked by name order must carry one of the walked extensions. The record names the archive.
- A member with an extension the operation does not scan can win that pick. That leaves the archive out.
- When `input` is a single file, the request runs as a single-file request instead of failing.

Output rules:

- `options.output_dir` mirrors the source tree under itself.
- For `nx.split` and `xenon.convert`, `options.output_dir` is the root under which each child writes its own `<name>_split` or `<name>_god` directory. A non-recursive request treats it as the output directory itself.
- With a single-file input, `nx.split` and `xenon.convert` still name their output directory the batch way: `<name>_split` or `<name>_god`, under `output_dir` when set. Setting `output` overrides this.

Read-only and verify runs:

- Read-only operations (`hash` and the `*.verify` operations) skip the free-space preflight. They open archives as well.
- `chd.verify` with `options.fix: true` rewrites the header SHA-1s only on a real run. Under `dry_run` it verifies read-only and never writes.
- `fix` rejects an archive input with `invalid_argument` ("fix needs a plain .chd, not an archive").
- A recursive fix run walks plain files only, dry run or not.

#### Hashing

- A single `hash` of an archive returns the digests of the member inside it when the archive holds a known image. That means any format `info` reads except `cue` and `gdi`, plus `nca`, `ncz`, and `nkit`. Otherwise it returns the digests of the archive bytes.
- A recursive `hash` walks every file under `input`, like the CLI. It applies the same rule to each archive. An archive that cannot be listed is hashed as raw bytes.
- Rows carry the walked path, not the member name.

#### Archives in write runs

- A write operation leaves out an archive whose member also sits unpacked beside it. The member is in a folder named after the archive, or at the member's own path. The plain file wins. This is logged and produces no record.
- A recursive run reports an archive it cannot read as a `skipped` record for write operations and a `failed` record for verify operations. The reason is in `error`.
- An archive whose own name carries one of the walked extensions (for example `game.iso.zip`) is a `failed` record in every run.

#### Output collisions

Two children of a recursive run can write the same output. Examples are two archives holding the same member name, a plain file and an archive member that share an output, and names that differ only in case.

- The first child that succeeds keeps the output. Each later one is a `skipped` record naming it.
- A plain file is decided before an archive.
- Names compare without regard to case, but not to Unicode normalization.

With `on_conflict: "overwrite"`:

- A child whose output is another input of the run waits until that input's own child has finished before replacing it. Records follow that order.
- A walked input is replaced only by an output with the same extension. For example, `ctr decrypt -R -f` regenerates `game.decrypted.cia` from `game.cia`.
- A conversion into another format, or one with `remove_partitions`, never overwrites a walked input. It is skipped. With an `output_template`, such an output is an error.
- A same-extension writer whose destination input was never read is skipped too.
- The check uses the mirrored path when `output_dir` is set.

Other policies keep or verify an existing output themselves. `on_conflict: "rename"` turns both checks off, since each child gets its own output. With an `output_template`, the [template conflict rules](cli.md#template-conflict-rules) replace both checks, because the rendered paths are not known in advance.

#### Migrate runs

A `*.migrate` request whose input is a zip, 7z, or tar archive reads the member's header before staging it, in a dry run too. A member that fails the check is rejected before extraction.

- `chd.migrate` fails on a v5 or newer CHD and on a member that is not a CHD.
- The other `*.migrate` operations fail on a member that is not a legacy container.
- A RAR member cannot be read partially, so it is checked after staging.

#### Existing outputs

Under `on_conflict: "error"`, a child whose output already exists is not a failure. The run stays `ok` with status 0. That file's record is `skipped`, with the refusal in its `error` field.

Any other child error is a `failed` record. The run ends with `partial_failure`, or `failed` when nothing succeeded.

### Responses

Responses include `schema`, `ok`, numeric `status`, string `code`, `message`, and optional `details`, `totals`, `records`, `events`, and operation-specific `data`. Show `message` to users. Keep `details` and record errors for diagnostics.

`message` is short and stable in shape:

| Case | Message |
|---|---|
| Conversion | `Wrote <path>` |
| Conflict skip | `Skipped existing <path>` |
| Single-file dry run | `Dry run planned.` |
| Batch | `<n> files completed (<ok> ok, <skipped> skipped).` or `<failed> of <n> files failed.` |

Records:

- Every file that ran, was skipped, or was planned produces a record in `records`. `totals` counts them, and its byte sums cover `ok` records only (see [Run reports](cli.md#run-reports)).
- Single-file requests produce records too, so `options.report` writes a report for them.
- A record's `operation` is the short verb of the operation name. `cso.compress` gives `compress`, and `cso.to_chd` gives `to-chd`. Under `dry_run`, ` (dry run)` is appended.
- Dry-run records carry the planned `output_path` and `output_bytes` 0. Their `status` is `skipped` (reason in `error`) when the plan keeps an existing output, and `ok` otherwise.

`data` depends on the operation:

- A dry run returns a plan line (`operation`, `input`, `output`, `decision`, `media`, `missing_keys`) for every operation that writes one output. That includes `wup.decrypt`, `wup.cdn_to_wua`, `rvl.cdn_to_wad`, `ctr.cdn_to_cia`, and `ctr.generate_cdn_ticket`. Recursive dry runs return `{ "plans": [...] }`.
- A conversion returns `{ "comparison": { ... } }` with `input_bytes`, `output_bytes`, `ratio_pct`, `input_format`, and `output_format`.
  - With `options.verify_after: true` it also carries `output_sha1` and a `verify` report (`ok`, `round_trip`, `message`).
  - A cancel during that pass ends the run as `cancelled`.
- `hash` returns the digests. A recursive `hash` returns an array of `{ "path", "digests" }` rows.
- `info` returns the info object with its `display` block. See [JSON output](library-tools.md#json-output).
- `organize` returns `rows`, one per library item. In a dry run, a game folder is one row. Its `folder` object holds the folder's `path`, the number of `files` it covers, and how many of them stay `unused`. A dry-run row whose keys are missing says so in `missing_keys`.
- Verify, playlist, and `dat.*` operations return their own structures.

| Status | Code |
| ---: | --- |
| 0 | `ok` |
| 1 | `failed` |
| 2 | `invalid_argument` |
| 3 | `partial_failure` |
| 130 | `cancelled` |
| 255 | `internal_error` |

## CLI echo

`runner_schema.cli` maps every operation to its CLI spelling. Hosts use it to show the equivalent command line.

| Field | Holds |
|---|---|
| `ops` | The subcommand path. |
| `flags` | The flag for each option field. `global` marks flags parsed before the subcommand. `kind` says how the value is passed. |
| `op_flags` | The option fields each subcommand accepts. |
| `output` | Where each subcommand takes its output path. |

Fields without a CLI equivalent are absent from `flags`.
