# Configuration

`rom-converto.toml` is optional. It sets defaults for repeated conversion options and holds named presets. Without a config file, commands use built-in defaults.

## Finding the config file

The CLI uses the first existing path in this order:

1. `--config <FILE>`. This is the only path considered when the flag is present.
   A missing file is an error.
2. `./rom-converto.toml`
3. `./.rom-converto.toml`
4. The user config file:

| Platform | Path |
|---|---|
| Linux | `~/.config/rom-converto/config.toml` |
| macOS | `~/Library/Application Support/rom-converto/config.toml` |
| Windows | `%APPDATA%\rom-converto\config.toml` |

Rules for the file:

- Malformed [TOML](https://toml.io/) and unknown keys are errors.
- Relative `output_dir`, `report`, and `clean_backup` paths resolve from the selected config file's directory.
- A leading `~` expands to the home directory.
- The GUI reads and writes presets in the same file. It keeps relative paths when it saves them.
- When no config file exists, the GUI creates the user config file on the first saved preset.
- `ROM_CONVERTO_CONFIG` is not a supported environment variable. Use `--config`.

## Precedence

For each setting, the CLI uses:

1. An explicit command-line flag.
2. The selected `--preset` value.
3. The matching top-level table.
4. The command's built-in default.

Preset tables merge field by field over their matching top-level table. A preset that sets only `dol.level`, for example, still inherits `dol.chunk_size` from `[dol]`. An unknown preset is an error.

## Tables and keys

| Table | Accepted keys |
|---|---|
| `[dol]`, `[rvl]` | `level`, `chunk_size`, `on_conflict`, `output_dir`, `report` |
| `[nx]` | `level`, `mode`, `block_size_exp`, `on_conflict`, `output_dir`, `report` |
| `[chd]` | `hunk_size`, `codecs`, `level`, `on_conflict`, `output_dir`, `report` |
| `[cso]` | `block_size`, `on_conflict`, `output_dir`, `report` |
| `[wup]` | `level`, `on_conflict` |
| `[dat]` | `api_base`, `report`, `input_checksum_min`, `input_checksum_max` |
| `[organize]` | `output_dir`, `output_template`, `on_conflict`, `report`, `dat`, `move_source`, `playlists`, `bundle`, `no_trim`, `no_migrate`, `no_decrypt`, `no_compress`, `filter_regex`, `filter_regex_exclude`, `filter_language`, `filter_region`, `no_type`, `only_type`, `only_retail`, `single`, `prefer_game_regex`, `prefer_verified`, `prefer_good`, `prefer_language`, `prefer_region`, `prefer_revision`, `prefer_retail`, `prefer_parent`, `prefer_filename_regex`, `dir_letter`, `dir_letter_count`, `dir_letter_limit`, `dir_letter_group`, `multi_disc_dirs`, `archive_format`, `zip_format`, `zip_exclude`, `link_mode`, `symlink_relative`, `remove_headers`, `trim_add_padding`, `clean`, `clean_exclude`, `clean_backup`, `move_delete_dirs` |

`[presets.NAME]` can contain any of these format tables. `on_conflict` accepts
`error`, `overwrite`, `skip`, `rename`, or `overwrite-invalid`.

Command-line selectors are not config settings. These include CHD `--cd`/`--dvd`/`--ld`, CSO `--format`, recursion, and output templates. The one exception is `[organize] output_template`, which mirrors the organize flag of the same name.

### Value ranges

`[dol] level` and `[rvl] level` also feed `convert`. They must fit the selected target's range:

- RVZ uses a Zstandard level.
- WIA accepts 0 through 9 for LZMA/LZMA2 and 1 through 9 for bzip2.
- WIA with `none` ignores level.

Override `--level` when you switch targets and the configured value is out of range.

- `chunk_size` is a power of two from 32 KiB through 2 MiB. It applies only to RVZ output on `convert`. WIA always uses 2 MiB chunks.
- `nx.level` is 1 through 22.
- `nx.block_size_exp` is 14 through 32.
- `wup.level` is 0 through 22.
- CHD `codecs` is an array, for example `['cdlz', 'cdzl', 'cdfl']`.

### Organize keys

`[organize]` mirrors the `rom-converto organize` flags. Key names are the flag names in snake_case, and the `--move` flag is the `move_source` key. List keys are arrays, for example `filter_language = ["EN", "FR"]`.

| Key | Values |
|---|---|
| `archive_format` | `zip` (default), `7z`, `tar`, or `tar.gz` (rar can be read but not written) |
| `zip_format` | `torrentzip` or `rvzstd` (applies only to zip) |
| `link_mode` | `hardlink`, `symlink`, or `reflink` |
| `move_delete_dirs` | `never`, `auto`, or `always` |
| `prefer_revision` | `older`, `newer`, or `any` (no preference) |
| `zip_exclude` | `""` is the explicit no-exclusion override |
| `remove_headers` | Extensions whose headers are stripped. `remove_headers = []` is the bare-flag form and strips every detected header. `["all"]` is equivalent. Omitting the key strips none. |

The empty `--remove-headers=` form is rejected.

These CLI-only flags are not config keys: `input_exclude`, `patch`, `patch_only`, `verify_after`, `max_depth`, `keys`, `allow_encrypted`, and `api_base`. GUI organize runs always use the public instance. The echoed CLI command reads the `[dat]` section's `api_base`.

```toml
[dol]
level = 18
chunk_size = 131072
output_dir = "./rvz"
on_conflict = "skip"

[nx]
level = 18
mode = "solid"
block_size_exp = 20

[chd]
hunk_size = 4096
codecs = ["cdlz", "cdzl", "cdfl"]

[presets.fast.dol]
level = 5

[presets.archive.nx]
level = 22
mode = "solid"
```

Run a preset with `rom-converto dol compress game.iso --preset fast`.

NX merge and split:

- They use the configured `nx.output_dir`, including presets. `--output-dir` overrides it.
- They do not inherit `nx.on_conflict`. Set their conflict policy on the command line.
- They inherit `nx.report`, like the other `nx` commands. Every merge and split run writes that report unless `--report` names another.

## Key files

Key files are not TOML settings. Name one with a flag, or put it where the key search finds it. See [Key files](keys.md) and its [search order](keys.md#search-order).

## Hash cache

The persistent hash and verify cache is separate from configuration. It lives at `rom-converto/hash-cache.json.gz` under the user config directory. Use
`--rebuild-cache` to recreate it. See [Hash and verify cache](cli.md#hash-and-verify-cache).
