# Technical details

This page holds the exact rules for archives, source deletion, and memory and size limits. The CLI and the desktop app share them except where noted, and everyday use does not need them.

## Archives

The archive types and the commands that open them are listed in [Archive input](cli.md#archive-input).

### Which member is read

- The first matching member in name order is extracted to a temporary directory. A cue or gdi sheet comes first and a `.md` member last.
- Cue and GDI track files are extracted with their sheet.
- Output is named after the member and written next to the archive, unless another output path is set.
- Directory outputs (`nx split`, `nx extract`, `xenon convert`, `ctr unbundle`) and `nx merge` are named after the archive.
- An archive holding several matching members converts only the first and logs a warning. This also holds for the archives a recursive run keeps.
- `nx merge` opens each of its inputs.
- `info` on an archive with no matching member reads the one 3DS, Wii, or Wii U CDN title it holds as a folder. Only its TMD, ticket, and the contents `info` reads are extracted, side by side: content 0, plus for a Wii U title the contents that hold `code/app.xml`, `meta/meta.xml`, `meta/iconTex.tga`, and `meta/bootTvTex.tga`. Each content stops at 64 MiB (16 MiB for Wii). That covers what `info` reads in practice; a 3DS icon or a Wii U `code/app.xml` stored past that point is not shown. A `.rar` content over that is skipped, since RAR cannot stop inside a file. The size shown still counts every file of the title. An archive with several titles fails.
- `hash` hashes the member of an archive that holds a known image (cue and gdi sheets do not count), and the archive bytes otherwise. `hash -R` does the same for every file it walks.
- `chd verify --fix` needs a plain `.chd`, so a single archive input is rejected. A recursive `--fix` run walks plain files only, with or without `--dry-run`.

### Limits

- Encrypted archives and plain `.gz` files are unsupported.
- RAR input is read only.
- The temp filesystem needs room for the unpacked input.
- The batch disk-space preflight counts an archive at its packed size. The per-file check before each write uses the extracted member.
- A 7z is refused when:
  - its decoders would need more than 1536 MiB
  - its header exceeds 4 MiB (roughly 30,000 members)
  - its start header is blank or points past the end of the file
  - it chains more than 4 coders
  - it uses BCJ2 (multiple packed streams per block), Brotli, Deflate64, AES encryption, or an unsupported coder layout
- 7z members decode on one thread. For archives written with multithreaded LZMA2, that is slower than multithreaded decoding.

### Recursive runs

Recursive runs (`-R`, `info --batch`) open archives too.

- An archive counts as an input when the member picked by name order carries one of the extensions the command scans. The report row names the archive.
- A member with an extension the command does not scan can win that pick. For example, an archive holding `a.avi` and `b.iso` is left out of `chd compress -R`.
- Archives without such a member are skipped, and so are `.part2.rar` and later volumes of a split set. The exception is `hash -R`, which hashes them as raw bytes.
- A conversion reports an archive it cannot read as a skipped row with the reason. A verify run and `info --batch` list it as a failed entry. Under `hash -R` an unreadable archive is hashed as raw bytes.
- An archive whose own name carries one of the scanned extensions (for example `game.iso.zip`) fails as its own row in every run.

### Unpacked twins

A conversion prefers a plain file to an archive. It leaves out an archive whose member also sits unpacked:

- beside the archive
- in a folder named after the archive
- at the member's own path below the archive's folder

This is logged but has no report row. It also applies under `--on-conflict rename` and `--output-template`. Verification, `hash`, and `info` keep both the archive and its unpacked twin.

### In the desktop app

- A folder scan queues an archive only when it holds a matching member. The match uses the extensions the page accepts, which match what the job later extracts with.
- On pages that write output, an archive whose member also sits unpacked beside it is left out in favor of the plain file. This covers a member in a folder named after the archive, or at the member's own path. Verify pages queue both.
- CLI conversions report an unlistable archive as a skipped row. The app queues it, and the job fails with the reason.
- The [7z limits](#limits) apply to app jobs too.

## Inputs that write the same output

A conversion also skips an input that would write the same output as another one. Its report row names that other input.

- The first one that succeeds keeps the output, and a plain file is decided before an archive.
- With `--on-conflict overwrite`, an input whose output is another input of the run waits until that input was processed. Then it replaces it.
- A walked input is only replaced by an output with the same extension (`ctr decrypt -R -f` regenerating `game.decrypted.cia` from `game.cia`). A conversion into another format, or one with `--remove-partitions`, never overwrites a walked input and is skipped. With an `--output-template`, such an output is an error. See [Template conflict rules](cli.md#template-conflict-rules).
- A same-extension writer whose destination input was never read is skipped too.
- `ctr convert -R` over `game.3ds` and `game.cia` skips both, since each would produce the other. It also skips a `game.cci` whose output is that `game.cia`.
- An input counts as read once its own conversion ran, even if it failed or was skipped as already done.
- With `--output-dir`, the comparison uses the mirrored output path.
- Other policies keep or verify an existing output themselves.
- Output names compare without regard to case, but not to Unicode normalization.
- `--on-conflict rename` turns both checks off, since each input gets its own name.
- With an `--output-template`, the [template conflict rules](cli.md#template-conflict-rules) replace both checks, because the rendered paths are not known in advance.

### Queued files in the app

The app does not compare the outputs of queued files. With On conflict set to Overwrite, these replace each other:

- two files that name the same output, for example:
  - the same game as `.zip` and `.7z`
  - a `.cso` and an `.iso` of the same game
  - a `.cue` and an archive holding its `.iso`
- a file whose output is another queued input (converting `game.3ds` replaces a queued `game.cia`)

The CLI's `-R` skips such duplicates (see above). There, a same-extension output only replaces an input already read. An output that would replace a walked input is always skipped when it has another format or leaves out partitions.

## Source deletion

The flags, the commands that accept them, and an example are in [Delete sources after conversion](batch-conversion.md#delete-sources-after-conversion).

### When a source is kept

A source stays when:

- the file failed or was skipped;
- the output already existed, also under `--on-conflict skip`, or under `overwrite-invalid` when it kept a valid output;
- the file is already in the target format;
- the source is outside the input folder;
- the folder is a symlink;
- a Wii U title folder holds something the WUA does not include, a Wii CDN folder something the WAD does not include, or an Xbox One or Series X|S dump folder something the X1Z file does not include (see below);
- a file of a PS5 game folder was added or changed while `ps5 compress` packed it (see below);
- a track is reached through a linked folder, or a folder that could hold another sheet naming it cannot be listed;
- the folder input is the current folder or one of its parents, your home folder or a folder holding it, or a drive root;
- another input in the same run already wrote that output and had its source deleted. The item fails, so `--on-conflict overwrite` never replaces the only copy of a game.

What the output does not include:

- For a loadiine title, anything beside `meta`, `code` and `content`.
- For a NUS title, an older `tmd.<N>`, a content file the chosen TMD does not list, or any subfolder.
- For a Wii CDN folder (`rvl cdn-to-wad`), any file or folder the WAD does not use, such as an older `tmd.<N>` or a `notes.txt`.
- For an Xbox One or Series X|S dump folder, a file added or changed after `x1z compress` read it. Files are compared by size and modification time. OS junk files do not count.
- For a PS5 game folder, a file added or changed since `ps5 compress` started. Files are compared the same way.

The run reports `kept <dir>: it holds <name>, which the output does not include`, and `--dry-run` reports the same. `x1z compress` and `ps5 compress` report `kept <dir>: <name> was added or changed after it was packed`. A dry run of them cannot, since it packs nothing.

With `--verify-after`, the source goes only after the output passed its check. Some formats have no output check, so they fail as unverified and keep their source:

- 3DS, Wii U, Xbox, Xbox 360, PS3 `.iso` and `.zar`, and PS5
- decompressed or extracted outputs: `cso`, `dol`/`rvl`, and `nx decompress`

X1Z output has a check: `--verify-after` runs `x1z verify` on it.

A source that cannot be removed fails its row. The output stays.

### What counts as the source

| Input | Deleted with it |
|---|---|
| Plain file | The file |
| `.cue` or `.gdi` | Every track it lists. See below |
| Split `game_partN.wud` set | All parts, or none |
| `.wbfs` | The `.wbf1` to `.wbf9` parts beside it |
| `ps3 decrypt` `.iso` | The `.iso` and its key file. See below |
| `wup compress` | Every input of the bundle and the key file a disc was read with. See below |
| `wup to-wux`, `wup to-wud` | The image only. Key files stay, because the output is still encrypted |
| Folder (Wii U title folder, Wii CDN folder, extracted Xbox or Xbox 360 tree, PS3 or PS5 game folder, Xbox One or Series X\|S dump folder) | The whole folder, unless the output was written inside it. A Wii U title folder, Wii CDN folder, PS5 game folder or Xbox One or Series X\|S dump folder stays when it holds anything the output does not include (see [When a source is kept](#when-a-source-is-kept)) |
| Archive | The archive, when the conversion used every entry in it. See below |

Details for the rows above:

- `.cue` or `.gdi`: a track another sheet still uses stays until the last of those sheets is converted. The whole set stays when it lists a file that is not read as whole tracks.
- `ps3 decrypt` `.iso`: the `<name>.dkey` or `<name>.key` beside it goes too, but only when the disc's key came from that file and it holds one key. A sibling the probe rejected stays. A list file such as `ps3_disc.keys` and the `--key` file stay too. So does an archive member's key when another file in the folder has the member's name. `--dry-run` lists both siblings, because a dry run resolves no key.
- `wup compress`: the key file goes when it holds one key. That is its `<name>.key`, or `game.key` beside `game.wud` or `game_part1.wud`. Every disc reads its own `<name>.key`, then `game.key`. So a key stays while another `.wud` or `.wux` in that folder, or a disc in an archive there, may still read it. It also stays when the folder, or an archive in it, cannot be read. With `--key`, every key file stays.
- Archive: a zip with a cue and its bins counts as fully used. OS junk entries do not count. Otherwise the archive stays. A split `name.part1.rar` goes with all its volumes. A set using the old `.rNN` volume names stays.

### Tracks shared by several sheets

A track is kept while any other sheet still names it. rom-converto looks for those sheets in the track's folder and every folder above it. A `-R` run also checks every sheet it collected. A sheet elsewhere that reaches the track only through a symbolic link is not seen.

### Empty folders and messages

After the deletion, a folder left empty, or holding only OS junk (`.DS_Store`, `Thumbs.db`, `desktop.ini`, `._` files), is removed with its junk. The cleanup then walks up to the parent folders.

- These folders stay: the folder you passed to `-R`, the folder of an output, and any folder that still holds another file. A warning names that file.
- For a single file run, only the file's own folder can go.
- Your home folder and the folders directly in it (such as Downloads or Desktop) always stay.

## Memory and large files

Payload memory does not grow with the size of the input file. Every operation reads and writes in fixed-size blocks, and `info` reads only headers and the metadata it reports. Block index tables (CHD maps, CSO indexes, RVZ and WIA group tables) stay in memory and take a few bytes per block.

| Topic | Detail |
|---|---|
| Demand decoding | `info` on Z3DS, NCZ, RVZ, WIA, GCZ, CHD, CSO, ZSO, DAX, ZAR, WUA and XEX decodes only the frames, blocks or hunks that hold the requested bytes. |
| WUX dedup table | `wup to-wux` keeps a dedup entry per unique 32 KiB sector, tens of MiB for a full disc. Its sector hashers share the 512 MiB worker working set (see [Worker memory](#worker-memory)). |
| GBA to CIA | `ctr gba-to-cia` holds the whole ROM in memory, at most 32 MiB. |
| X1Z tables | `x1z` commands keep the file and block tables in memory. All sections of a file besides its game data may take at most 256 MiB uncompressed. `compress` refuses a folder that needs more, and `extract` and `verify` report a file with more as not supported. `compress` also keeps a dedup entry per unique 128 KiB block. |
| Worker memory | Decoders with file-defined unit sizes and the ZAR, X1Z, Z3DS and NCZ block compressors size their pools against a 512 MiB working set per operation. See [Worker memory](#worker-memory). |
| Size checks | Declared sizes and counts are checked against the file before allocation. See [Size checks](#size-checks). |
| Sheets | CUE and GDI sheets are parsed line by line. See [Sheets](#sheets). |
| Organize and patch | Digests, torrentzip, tar, tar.gz and patch application stream in fixed chunks. A 7z output uses about 100 MiB per item. See [Organize and patch](#organize-and-patch). |
| Validation scope | `info` validates only the ranges it reads. `verify` checks structure and stored hashes; with `--full` (RVZ, CSO, Z3DS) it decodes every byte. Full conversions always decode every byte. |
| Hash cache | The persistent hash cache keeps up to 250,000 entries. See [Hash cache limits](#hash-cache-limits). |

### Worker memory

Decoders whose unit size comes from the file (CHD, CSO, X1Z, Z3DS, RVZ, NCZ blocks) and the ZAR, X1Z, Z3DS and NCZ block compressors size their worker pools against a 512 MiB working set per operation. The budget counts codec contexts, queued units and the writer queue.

- Default unit sizes keep full parallelism. Only user-chosen unit sizes far above the defaults shrink the pool, for example NCZ blocks of 256 MiB.
- A unit that does not fit the working set on its own is never rejected. It is decoded on one worker with at most two units live (one decoding, one being written).
- Z3DS frames, plain and packed RVZ chunks, and NCZ blocks use a streaming codec. Such a unit that does not fit streams in 4 MiB pieces instead of being held whole. WIA groups and CHD hunks are held whole, because the format compresses each as one stream.
- The legacy GCZ, WIA and NKit readers used by `migrate` and `verify` run at most one worker per core. They hold at most about 128 MiB of groups in flight (`in_flight_cap`), so large blocks or chunks reduce the worker count.
- Memory for these readers is the file's block or chunk size times the worker count. WIA LZMA files add the dictionary per worker. Files declaring a dictionary above 256 MiB are rejected.
- Solid NSZ and XCZ compression uses zstd's multithreaded mode with one job per core. Its memory depends on the level and the core count, not on the input size.
- The desktop app can run up to eight operations at once, each with its own budget.

### Hash cache limits

The persistent hash cache keeps up to 250,000 entries. Beyond that, a run that stores the cache evicts the entries least recently written or used. A cache file that decodes to more than 256 MiB is ignored and rebuilt.

### Size checks

Sizes and counts declared inside a file are checked against the file before anything is allocated. Metadata memory scales with what is actually stored on disk, not with a declared value. For RVZ, the checks reject:

- chunk sizes that are neither a power of two of at least 32 KiB nor a multiple of 2 MiB
- any group with stored bytes past the end of the file
- raw regions that under-declare the groups their span needs
- partition data entries whose second entry does not continue the first on a chunk boundary
- group and raw-data tables whose stored size exceeds zstd's worst-case expansion for the declared entry count
- table streams that decode past the declared entry count
- groups whose stored bytes or declared packed record stream exceed the chunk's worst-case size
- stored packed groups whose size differs from their declared record stream
- ISO sizes above 64 GiB

For PS4 packages, the checks reject:

- more than 524,288 inodes, or a file system of more than 134,217,728 blocks
- a file list that takes more than 64 MiB of memory
- more than 4 GiB of directory blocks, where a block counts as at least 64 KiB (about 65,000 folders)
- compressed blocks above 64 KiB, the size packages use
- files that share data, and files or entries that are larger together than what holds them

An entry name over 256 bytes counts as no name.

For ZAR, the checks reject an offset, name or file table above 64 MiB, a file list that takes more than 64 MiB of memory, and files that are larger together than the data blocks.

`info` and conversion refuse a partitioned RVZ whose chunk size exceeds 2 MiB, and `verify` reports it as unverifiable. `info` retains only the entries it reports (for example PKG artwork and SFO items, CHD metadata tags without their payloads).

### Sheets

CUE and GDI sheets are parsed line by line. A single line is kept up to 16 MiB, far beyond any directive, so a bogus multi-gigabyte sheet never loads whole. CUE FILE names and GDI track file names must stay inside the sheet's folder. These are refused:

- absolute paths
- `..` that climbs above the sheet's folder
- a `\` in a name on Linux and macOS
- a `:` in a name on Windows

### Organize and patch

- Per-unit digests (the patch CRC pass and DAT matching) stream in 4 MiB chunks.
- Torrentzip, tar, tar.gz, and patch application stream in fixed chunks.
- A 7z output uses about 100 MiB per item at the normal preset (single-threaded per item).
- An existing `.m3u` playlist is compared under a 16 MiB cap. Anything larger warns and counts as differing.
