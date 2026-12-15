use crate::commands::info_command::InfoCommand;
use crate::commands::{BatchArgs, ConflictArgs, ConflictPolicyArg, OutputArgs, SourceArgs};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

use crate::commands::support::{DispatchCtx, require_dir, require_input, save_info_icon};
use crate::util::{ensure_input_exists, resolve_policy};
use crate::{batch, config, info_print};
use anyhow::Result;
use rom_converto_lib::info::{InfoOptions, InfoResult};
use rom_converto_lib::nintendo::nx::{keys_dirs, verify_container_async};
use rom_converto_lib::runner::models::{RunOptions, WupTitleInputOption};
use rom_converto_lib::util::{CancelToken, ConflictPolicy, FileStatus, ProgressReporter};

/// Commands specific to Nintendo Switch (NX) NSP/XCI containers
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum NxCommands {
    Compress(NxCompressCommand),
    Decompress(NxDecompressCommand),
    Decrypt(NxDecryptCommand),
    DecryptFirmware(NxDecryptFirmwareCommand),
    Verify(NxVerifyCommand),
    Merge(NxMergeCommand),
    Split(NxSplitCommand),
    Extract(NxExtractCommand),
    Pack(NxPackCommand),
    Unpack(NxUnpackCommand),
    Rebuild(NxRebuildCommand),
    Info(InfoCommand),
}

/// Compress an NSP into NSZ or an XCI into XCZ
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Compress an NSP into NSZ or an XCI into XCZ\n\nNCAs inside the container are decrypted, zstd-compressed, and packaged with the already-derived per-section keys cached in NCZSECTN.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto nx compress game.nsp\n  Explicit output: rom-converto nx compress game.xci game.xcz\n  Whole folder:    rom-converto nx compress -R ./roms --output-dir ./nsz\n"
)]
pub struct NxCompressCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Input NSP or XCI, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path. Defaults to the input path with the extension switched (.nsp -> .nsz, .xci -> .xcz)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output path. Defaults to the input path with the extension switched (.nsp -> .nsz, .xci -> .xcz)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Zstd compression level. nsz default is 18; the maximum 22 needs over 1 GiB of RAM during decompression on the Switch
    #[arg(
        short = 'l',
        long = "level",
        value_name = "LEVEL",
        value_parser = clap::value_parser!(i32).range(1..=22)
    )]
    pub level: Option<i32>,

    /// Compression mode. `solid` writes one zstd frame per NCA (smaller output, default for NSP). `block` writes independent zstd frames per fixed-size block (random read friendly, default for XCI)
    #[arg(long = "mode", value_parser = ["solid", "block"])]
    pub mode: Option<String>,

    /// Block-mode block size, expressed as a power of two (`exp` in `1 << exp` bytes). nsz default is 20 (1 MiB). Range 14..=32
    #[arg(long = "block-size-exp", value_parser = clap::value_parser!(u8).range(14..=32))]
    pub block_size_exp: Option<u8>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Compress every .nsp and .xci found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Decompress an NSZ back to NSP or an XCZ back to XCI
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto nx decompress game.nsz\n  Explicit output: rom-converto nx decompress game.xcz game.xci\n  Whole folder:    rom-converto nx decompress -R ./nsz --output-dir ./roms\n"
)]
pub struct NxDecompressCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Input NSZ or XCZ, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path. Defaults to the input path with the extension switched (.nsz -> .nsp, .xcz -> .xci)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output path. Defaults to the input path with the extension switched (.nsz -> .nsp, .xcz -> .xci)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Decompress every .nsz and .xcz found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Decrypt an NSP or XCI into NxEmu's DNSP or DXCI
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Decrypt an NSP or XCI into NxEmu's DNSP or DXCI\n\nEvery NCA is rewritten as plaintext and the container keeps its layout. The output only loads in NxEmu; other emulators use the encrypted NSP/XCI.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto nx decrypt game.nsp\n  Explicit output: rom-converto nx decrypt game.xci game.dxci\n  Whole folder:    rom-converto nx decrypt -R ./roms --output-dir ./nxemu\n"
)]
pub struct NxDecryptCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Input NSP or XCI, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path. Defaults to the input path with the extension switched (.nsp -> .dnsp, .xci -> .dxci)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output path. Defaults to the input path with the extension switched (.nsp -> .dnsp, .xci -> .dxci)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Decrypt every .nsp and .xci found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,
}

/// Decrypt a Switch firmware dump into a firmware .dnsp for NxEmu
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Decrypt a Switch firmware dump into a firmware .dnsp for NxEmu\n\nINPUT is a folder or .zip holding the firmware's .nca files. Every NCA is rewritten as plaintext under its original name and packed into one .dnsp that NxEmu installs as firmware. The run prints the firmware version.",
    after_long_help = "EXAMPLES:\n  Firmware zip:    rom-converto nx decrypt-firmware \"Firmware 23.0.1.zip\"\n  Firmware folder: rom-converto nx decrypt-firmware ./Firmware ./firmware.dnsp\n"
)]
pub struct NxDecryptFirmwareCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Firmware folder or .zip of .nca files
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output path. Defaults to the input with .zip replaced by .dnsp, or the folder name plus .dnsp
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output path. Defaults to the input with .zip replaced by .dnsp, or the folder name plus .dnsp
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with_all = ["output", "output_dir"]
    )]
    pub output_flag: Option<PathBuf>,

    /// Directory to write the .dnsp into. Created if missing. Defaults to next to the input
    #[arg(long = "output-dir", value_name = "DIR", conflicts_with = "output")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with_all = ["output", "output_flag"],
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    #[command(flatten)]
    pub conflict: ConflictArgs,
}

/// Check that the header and section start of every NCA in a Switch container decrypt
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    after_long_help = "EXAMPLES:\n  Single file:  rom-converto nx verify game.nsp\n  Whole folder: rom-converto nx verify -R ./roms\n"
)]
pub struct NxVerifyCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Input container (NSP / NSZ / XCI / XCZ, a decrypted DNSP / DXCI, or a NUP / NX archive), or a directory with --recursive. NUP and NX archives need no keys
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Verify every .nsp, .xci, .nsz, .xcz, .dnsp, .dxci, .nup and .nx found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,
}

/// Merge a base container with its update and DLC into a single super NSP or XCI
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Merge a base container with its update and DLC into a single super NSP or XCI\n\nThe highest-version content metadata wins per title; NCAs shared between inputs are deduplicated. `--format nsp` (default) accepts a mix of NSP and XCI inputs; `--format xci` also accepts NSP inputs. Content that uses a title key is converted using the common tickets in those NSPs.\n\nPass a game folder to merge every NSP and XCI inside it into `<folder> (Merged)` next to the folder. With --recursive, INPUT is a folder of game folders: each subfolder is one game (base + updates + DLC) and is merged on its own. Games whose output already exists are skipped, and one failing game does not stop the others. Keep earlier merged outputs out of the game folders.",
    after_long_help = "EXAMPLES:\n  Super NSP: rom-converto nx merge base.nsp update.nsp dlc.nsp -o super.nsp\n  Super XCI: rom-converto nx merge base.xci update.nsp dlc.nsp --format xci -o super.xci\n  One game folder: rom-converto nx merge ./games/Game\n  Every game folder: rom-converto nx merge ./games -R --output-dir ./merged\n"
)]
pub struct NxMergeCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Base container plus its update and DLC containers, in any order, or one game folder holding them. With --recursive, one folder of game folders. NSZ/XCZ inputs must be decompressed first
    #[arg(required = true, num_args = 1.., value_name = "INPUT")]
    pub inputs: Vec<PathBuf>,

    /// Output path. Defaults to `<first input's name> (Merged).<nsp|xci>` next to the first input
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with_all = ["output_dir", "recursive"]
    )]
    pub output: Option<PathBuf>,

    /// Directory to write the merged files into. Created if missing. Defaults to next to each game folder (or next to the first input)
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with = "output",
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// Output container format. `nsp` (default) accepts a mix of NSP and XCI inputs; `xci` also accepts NSP inputs, converting title-key content with the common tickets in those NSPs
    #[arg(long = "format", value_parser = ["nsp", "xci"])]
    pub format: Option<String>,

    /// Merge every game folder under INPUT, one output per subfolder. Each subfolder holding a .nsp or .xci (or an archive holding one) is one game (base + updates + DLC); loose files in INPUT are ignored. --max-depth counts from each game folder
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    #[command(flatten)]
    pub batch: BatchArgs,
}

/// Split a super NSP or XCI into one NSP per title
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    after_long_help = "EXAMPLES:\n  rom-converto nx split super.nsp\n  rom-converto nx split super.xci --output-dir ./split\n  rom-converto nx split ./merged -R --output-dir ./titles\n"
)]
pub struct NxSplitCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Input NSP or XCI containing multiple titles, or a directory with --recursive. NSZ/XCZ inputs must be decompressed first
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Directory to write the per-title `.nsp` outputs into. Created if missing. Defaults to `<input's name>_split` next to the input. With --recursive, each input gets its own `<name>_split` directory under it, mirroring the scanned tree
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE",
        help = output_template_help!(title)
    )]
    pub output_template: Option<String>,

    /// What to do when the output directory already exists: error, overwrite, or skip. `rename` is rejected for directory outputs
    #[arg(long = "on-conflict", value_enum)]
    pub on_conflict: Option<ConflictPolicyArg>,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,

    /// Split every .nsp and .xci under INPUT, descending into subdirectories. Archives holding one are opened
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,
}

/// Extract the RomFS and ExeFS of base games, updates and DLC
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract the RomFS and ExeFS of base games, updates and DLC\n\nEach title is written to `<output dir>/<TITLE ID>/romfs` and `<output dir>/<TITLE ID>/exefs`. An update passed with its base game patches the RomFS and supplies the ExeFS; the highest version wins. DLC has a RomFS only. An update without its base game extracts its ExeFS only.",
    after_long_help = "EXAMPLES:\n  rom-converto nx extract game.nsp\n  rom-converto nx extract base.nsp update.nsp dlc.nsp --output-dir ./out\n  rom-converto nx extract game.xci --romfs\n"
)]
pub struct NxExtractCommand {
    /// Path to `prod.keys`. Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Base game plus its updates and DLC (NSP, XCI, NSZ or XCZ), in any order
    #[arg(required = true, num_args = 1.., value_name = "INPUT")]
    pub inputs: Vec<PathBuf>,

    /// Directory to write the `<TITLE ID>` folders into. Created if missing. Defaults to `<first input's name>` next to the first input
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE",
        help = output_template_help!(folder)
    )]
    pub output_template: Option<String>,

    /// Extract only the RomFS. With neither --romfs nor --exefs, both are extracted
    #[arg(long, default_value_t = false)]
    pub romfs: bool,

    /// Extract only the ExeFS. With neither --romfs nor --exefs, both are extracted
    #[arg(long, default_value_t = false)]
    pub exefs: bool,

    /// What to do when a `<TITLE ID>/romfs` or `/exefs` directory already holds files: error, overwrite, or skip. `rename` is rejected for directory outputs
    #[arg(long = "on-conflict", value_enum)]
    pub on_conflict: Option<ConflictPolicyArg>,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,
}

/// Pack a Switch game into a .nup or .nx archive
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Pack a Switch game into a .nup or .nx archive\n\nINPUT is the .nsp, .nsz, .xci, .xcz, .dnsp or .dxci files of one game (base, updates and DLC), a folder holding them in any of its subfolders, a RAW dump folder with the decrypted exefs and romfs trees (`base/`, `updates/<version>/` and `dlc/<add-on id>/<version>/`, or `exefs/` and `romfs/` at its root), or a .nup or .nx to convert to the other format. Encrypted containers need prod.keys; decrypted ones (.dnsp, .dxci) do not. Switch 2 content is refused; pack it with `nx2 pack`.",
    after_long_help = "EXAMPLES:\n  Containers: rom-converto nx pack base.nsp update.nsp dlc.nsp --format nx --keys prod.keys\n  Game folder: rom-converto nx pack ./Game --format nup\n  Decrypted:  rom-converto nx pack game.dnsp --format nx\n  RAW dump:   rom-converto nx pack ./dump --format nup\n  NUP to NX:  rom-converto nx pack game.nup --format nx -o game.nx\n"
)]
pub struct NxPackCommand {
    /// Path to `prod.keys`, needed only for encrypted containers (.nsp, .nsz, .xci, .xcz). Without it, `prod.keys` is searched beside the input, the executable, the current directory, the config folder, then `~/.switch`. See docs/keys.md
    #[arg(long = "keys", value_name = "PRODKEYS")]
    pub keys: Option<PathBuf>,

    /// Switch containers (.nsp, .nsz, .xci, .xcz, .dnsp, .dxci) of one game or a folder holding them in any of its subfolders, a RAW dump folder, or a .nup or .nx to convert to the other format
    #[arg(required = true, num_args = 1.., value_name = "INPUT")]
    pub inputs: Vec<PathBuf>,

    /// Output path. Defaults to `<input's name>.<nup|nx>` next to the first input
    #[arg(short = 'o', long = "output", value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with = "output",
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// Folder the --output-template result goes in. Defaults to the current directory.
    #[arg(
        long = "output-dir",
        value_name = "DIR",
        requires = "output_template",
        conflicts_with = "output"
    )]
    pub output_dir: Option<PathBuf>,

    /// Archive format to write: `nup` or `nx`
    #[arg(long = "format", value_parser = ["nup", "nx"])]
    pub format: String,

    /// Zstd compression level, 1 to 22. Defaults to 3
    #[arg(
        short = 'l',
        long = "level",
        value_name = "LEVEL",
        value_parser = clap::value_parser!(i32).range(1..=22)
    )]
    pub level: Option<i32>,

    #[command(flatten)]
    pub conflict: ConflictArgs,
}

/// Unpack a .nup or .nx archive into a RAW dump folder
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Unpack a .nup or .nx archive into a RAW dump folder\n\nThe folder holds `base/`, `updates/<version>/` and `dlc/<add-on id>/<version>/`, each with its exefs and romfs trees, plus control.nacp and icons when the archive has them. Packing the folder again gives the same files. Switch and Switch 2 archives both unpack.",
    after_long_help = "EXAMPLES:\n  rom-converto nx unpack game.nup\n  rom-converto nx unpack game.nx --output-dir ./dump\n  rom-converto nx unpack ./archives -R --output-dir ./dumps\n"
)]
pub struct NxUnpackCommand {
    /// Input .nup or .nx, or a directory with --recursive
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Folder to write the dump into. Created if missing. Defaults to `<input's name>` next to the input. With --recursive, each input gets its own `<name>` folder under it, mirroring the scanned tree
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE",
        help = output_template_help!(folder)
    )]
    pub output_template: Option<String>,

    /// What to do when the output folder already holds files: error, overwrite, or skip. `rename` is rejected for directory outputs
    #[arg(long = "on-conflict", value_enum)]
    pub on_conflict: Option<ConflictPolicyArg>,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,

    /// Unpack every .nup and .nx under INPUT, descending into subdirectories. Archives holding one are opened
    #[arg(long, short = 'R', default_value_t = false)]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,
}

/// Rebuild the DNSP and DXCI files of the containers a .nx was packed from
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Rebuild the DNSP and DXCI files of the containers a .nx was packed from\n\nEach file is byte for byte what `nx decrypt` writes for the container it was packed from; an NSZ or XCZ gives the DNSP or DXCI of the decompressed NSP or XCI. Only a .nx packed from NSP, NSZ, XCI, XCZ, DNSP or DXCI files can be rebuilt.",
    after_long_help = "EXAMPLES:\n  rom-converto nx rebuild game.nx\n  rom-converto nx rebuild game.nx other.nx --output-dir ./nxemu\n"
)]
pub struct NxRebuildCommand {
    /// Input .nx files
    #[arg(required = true, num_args = 1.., value_name = "INPUT")]
    pub inputs: Vec<PathBuf>,

    /// Directory to write the rebuilt files into. Created if missing. Defaults to each input's folder
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE",
        help = output_template_help!(title)
    )]
    pub output_template: Option<String>,

    /// What to do when a rebuilt file already exists: error, overwrite, or skip that input. `rename` is rejected
    #[arg(long = "on-conflict", value_enum)]
    pub on_conflict: Option<ConflictPolicyArg>,

    /// Alias for --on-conflict overwrite
    #[arg(
        long,
        short = 'f',
        default_value_t = false,
        conflicts_with = "on_conflict"
    )]
    pub force: bool,
}

/// Verifies one Switch container or `.nup` / `.nx` archive and logs a
/// verdict per NCA, file or block. `exts` picks the member of an archive.
pub(crate) async fn verify_file(
    progress: &dyn ProgressReporter,
    input: &Path,
    exts: &[&str],
    keys: Option<&Path>,
    cancel: &CancelToken,
) -> Result<()> {
    ensure_input_exists(input)?;
    let resolved = rom_converto_lib::util::resolve_input(input, exts, cancel)?;
    let keys = rom_converto_lib::nintendo::nx::verify::verify_keys(
        resolved.path(),
        keys,
        &keys_dirs(Some(input)),
    )?;
    let result = verify_container_async(
        resolved.path().to_path_buf(),
        keys,
        progress,
        CancelToken::new(),
    )
    .await?;
    log::info!("Container kind: {}", result.kind);
    log::info!("Overall: {}", if result.ok { "OK" } else { "FAIL" });
    for v in &result.ncas {
        let prefix = match &v.partition {
            Some(p) => format!("[{p}] "),
            None => String::new(),
        };
        log::info!(
            "  {prefix}{}: {} (sections mismatched: {})",
            v.name,
            if v.ok { "OK" } else { "FAIL" },
            v.mismatched_sections
        );
    }
    if !result.ok {
        anyhow::bail!("verification failed");
    }
    Ok(())
}

/// Prints `nx info` and `nx2 info` through the shared info reader, so
/// firmware folders and zips read as they do for `info`. Results of other
/// consoles are refused.
pub(crate) fn print_info(cmd: &InfoCommand, cancel: &CancelToken) -> Result<()> {
    let input = cmd.checked_input()?;
    let opts = InfoOptions {
        keys_path: cmd.keys.clone(),
        ..InfoOptions::default()
    };
    let info = rom_converto_lib::info::read_input_info(input, &opts, cancel)?;
    anyhow::ensure!(
        matches!(
            info,
            InfoResult::Nx(_)
                | InfoResult::NxFirmware(_)
                | InfoResult::Nup(_)
                | InfoResult::Nxar(_)
                | InfoResult::NxRaw(_)
        ),
        "{} is not a Switch container, NUP, NX, RAW or firmware dump",
        input.display()
    );
    if let Some(dir) = &cmd.save_icon {
        save_info_icon(&info, dir)?;
    }
    info_print::print(&info, cmd.json)
}

/// `nx decompress` and `nx decrypt` are the same dispatch up to the
/// runner op name.
#[allow(clippy::too_many_arguments)]
async fn run_nx_transform(
    ctx: &batch::BatchRun<'_>,
    operation: &str,
    eff: &rom_converto_lib::config::NxDefaults,
    input: PathBuf,
    output: Option<PathBuf>,
    keys: Option<PathBuf>,
    recursive: bool,
    out: &OutputArgs,
    batch_args: &BatchArgs,
    conflict: &ConflictArgs,
    source: &SourceArgs,
    skip_space_check: bool,
) -> Result<()> {
    require_input(&input, recursive)?;
    let mut options = RunOptions::from(batch::Common {
        recursive,
        output_dir: out.output_dir.clone().or_else(|| eff.output_dir.clone()),
        output_template: out.output_template.clone(),
        max_depth: batch_args.max_depth,
        report: batch_args.report.clone().or_else(|| eff.report.clone()),
        policy: resolve_policy(
            conflict.on_conflict,
            conflict.force,
            config::policy_fallback(&eff.on_conflict)?,
        ),
        skip_space_check,
    });
    options.keys = keys;
    source.apply(&mut options);
    batch::run(ctx, operation, input, output, options).await?;
    Ok(())
}

/// Runs one `nx` subcommand.
pub async fn run(command: NxCommands, ctx: DispatchCtx<'_>) -> Result<()> {
    let DispatchCtx {
        progress,
        total_progress,
        effective,
        dry_run,
        skip_space_check,
        cancel,
        cache,
        config,
        preset,
        ..
    } = ctx;
    let run = batch::BatchRun {
        progress: &progress,
        total_progress: &total_progress,
        cache,
        cancel: &cancel,
        config,
        preset,
        dry_run,
    };
    match command {
        NxCommands::Compress(cmd) => {
            let eff = &effective.nx;
            require_input(&cmd.input, cmd.recursive)?;
            let block_size_exp = cmd.block_size_exp.or(eff.block_size_exp);
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.out.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report.or_else(|| eff.report.clone()),
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.keys = cmd.keys;
            options.level = cmd.level.or(eff.level);
            // A bare --block-size-exp still selects block mode, as it did
            // before the runner picked the mode apart from the exponent.
            options.mode = cmd
                .mode
                .or_else(|| eff.mode.clone())
                .or_else(|| block_size_exp.map(|_| "block".to_string()));
            options.block_size_exp = block_size_exp.map(u32::from);
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "nx.compress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        NxCommands::Decompress(cmd) => {
            run_nx_transform(
                &run,
                "nx.decompress",
                &effective.nx,
                cmd.input,
                cmd.output_flag.or(cmd.output),
                cmd.keys,
                cmd.recursive,
                &cmd.out,
                &cmd.batch,
                &cmd.conflict,
                &cmd.source,
                skip_space_check,
            )
            .await?;
        }
        NxCommands::Decrypt(cmd) => {
            run_nx_transform(
                &run,
                "nx.decrypt",
                &effective.nx,
                cmd.input,
                cmd.output_flag.or(cmd.output),
                cmd.keys,
                cmd.recursive,
                &cmd.out,
                &cmd.batch,
                &cmd.conflict,
                &SourceArgs::default(),
                skip_space_check,
            )
            .await?;
        }
        NxCommands::DecryptFirmware(cmd) => {
            let eff = &effective.nx;
            ensure_input_exists(&cmd.input)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.output_template,
                max_depth: None,
                report: eff.report.clone(),
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.keys = cmd.keys;
            let response = batch::run(
                &run,
                "nx.decrypt_firmware",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
            if response.records.iter().any(|r| r.status == FileStatus::Ok) {
                log::info!("{}", response.message);
            }
        }
        NxCommands::Verify(cmd) => {
            if cmd.recursive {
                require_dir(&cmd.input)?;
                batch::nx_verify(
                    &progress,
                    &total_progress,
                    &cmd.input,
                    &["nsp", "xci", "nsz", "xcz", "dnsp", "dxci", "nup", "nx"],
                    cmd.keys.as_deref(),
                    cmd.max_depth,
                    &cancel,
                )
                .await?;
                return Ok(());
            }
            verify_file(
                &progress,
                &cmd.input,
                &[
                    "nsp", "xci", "nca", "nsz", "xcz", "ncz", "dnsp", "dxci", "nup", "nx",
                ],
                cmd.keys.as_deref(),
                &cancel,
            )
            .await?;
        }
        NxCommands::Merge(cmd) => {
            let eff = &effective.nx;
            if cmd.recursive {
                anyhow::ensure!(
                    cmd.inputs.len() == 1,
                    "--recursive takes exactly one INPUT directory"
                );
                require_dir(&cmd.inputs[0])?;
            } else {
                for input in &cmd.inputs {
                    ensure_input_exists(input)?;
                }
            }
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report.or_else(|| eff.report.clone()),
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.keys = cmd.keys;
            options.format = Some(cmd.format.unwrap_or_else(|| "nsp".to_string()));
            // One directory is a game folder (or, with -R, a folder of them); the
            // runner lists its files itself.
            if !(cmd.recursive || cmd.inputs.len() == 1 && cmd.inputs[0].is_dir()) {
                options.inputs = Some(
                    cmd.inputs
                        .iter()
                        .cloned()
                        .map(WupTitleInputOption::Path)
                        .collect(),
                );
            }
            let first = cmd.inputs[0].clone();
            let response = batch::run(&run, "nx.merge", first, cmd.output, options).await?;
            // A batch prints its own summary, and a dry run wrote nothing.
            if !dry_run
                && !cmd.recursive
                && let Some(record) = response.records.first()
                && record.status == FileStatus::Ok
            {
                log::info!("wrote {}", record.output_path);
            }
        }
        NxCommands::Extract(cmd) => {
            let eff = &effective.nx;
            for input in &cmd.inputs {
                ensure_input_exists(input)?;
            }
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(cmd.on_conflict, cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            options.keys = cmd.keys;
            options.romfs = cmd.romfs.then_some(true);
            options.exefs = cmd.exefs.then_some(true);
            options.inputs = Some(
                cmd.inputs
                    .iter()
                    .cloned()
                    .map(WupTitleInputOption::Path)
                    .collect(),
            );
            let first = cmd.inputs[0].clone();
            let response = batch::run(&run, "nx.extract", first, None, options).await?;
            if response.records.iter().any(|r| r.status == FileStatus::Ok) {
                log::info!("{}", response.message);
            }
        }
        NxCommands::Pack(cmd) => {
            let eff = &effective.nx;
            for input in &cmd.inputs {
                ensure_input_exists(input)?;
            }
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    config::policy_fallback(&eff.on_conflict)?,
                ),
                skip_space_check,
            });
            options.keys = cmd.keys;
            options.format = Some(cmd.format);
            options.level = cmd.level;
            if cmd.inputs.len() > 1 {
                options.inputs = Some(
                    cmd.inputs
                        .iter()
                        .cloned()
                        .map(WupTitleInputOption::Path)
                        .collect(),
                );
            }
            let first = cmd.inputs[0].clone();
            batch::run(&run, "nx.pack", first, cmd.output, options).await?;
        }
        NxCommands::Unpack(cmd) => {
            let eff = &effective.nx;
            require_input(&cmd.input, cmd.recursive)?;
            // A single input's `--output-dir` is the dump folder itself. The
            // config fallback is a parent that gets `<name>` under it, so an
            // overwrite never replaces the configured folder.
            let (output, output_dir) = match (
                cmd.recursive || cmd.output_template.is_some(),
                cmd.output_dir,
            ) {
                (false, Some(dir)) => (Some(dir), eff.output_dir.clone()),
                (_, dir) => (None, dir.or_else(|| eff.output_dir.clone())),
            };
            let options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir,
                output_template: cmd.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report.or_else(|| eff.report.clone()),
                policy: resolve_policy(cmd.on_conflict, cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            let response = batch::run(&run, "nx.unpack", cmd.input, output, options).await?;
            if response.records.iter().any(|r| r.status == FileStatus::Ok) {
                log::info!("{}", response.message);
            }
        }
        NxCommands::Rebuild(cmd) => {
            let eff = &effective.nx;
            for input in &cmd.inputs {
                ensure_input_exists(input)?;
            }
            let mut options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(cmd.on_conflict, cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            if cmd.inputs.len() > 1 {
                options.inputs = Some(
                    cmd.inputs
                        .iter()
                        .cloned()
                        .map(WupTitleInputOption::Path)
                        .collect(),
                );
            }
            let first = cmd.inputs[0].clone();
            let response = batch::run(&run, "nx.rebuild", first, None, options).await?;
            if response.records.iter().any(|r| r.status == FileStatus::Ok) {
                log::info!("{}", response.message);
            }
        }
        NxCommands::Split(cmd) => {
            let eff = &effective.nx;
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.output_dir.or_else(|| eff.output_dir.clone()),
                output_template: cmd.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report.or_else(|| eff.report.clone()),
                policy: resolve_policy(cmd.on_conflict, cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            options.keys = cmd.keys;
            let response = batch::run(&run, "nx.split", cmd.input, None, options).await?;
            if response.records.iter().any(|r| r.status == FileStatus::Ok) {
                log::info!("{}", response.message);
            }
        }
        NxCommands::Info(cmd) => print_info(&cmd, &cancel)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Harness {
        #[command(subcommand)]
        cmd: NxCommands,
    }

    #[test]
    fn parses_compress_minimal() {
        let h = Harness::parse_from(["bin", "compress", "game.nsp"]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.input, PathBuf::from("game.nsp"));
        assert!(c.output.is_none());
        assert!(c.level.is_none());
    }

    #[test]
    fn parses_compress_with_keys_level_mode() {
        let h = Harness::parse_from([
            "bin",
            "compress",
            "--keys",
            "/k/prod.keys",
            "-l",
            "18",
            "--mode",
            "block",
            "--block-size-exp",
            "20",
            "-o",
            "out.nsz",
            "game.nsp",
        ]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.keys, Some(PathBuf::from("/k/prod.keys")));
        assert_eq!(c.level, Some(18));
        assert_eq!(c.mode.as_deref(), Some("block"));
        assert_eq!(c.block_size_exp, Some(20));
        assert_eq!(c.output_flag, Some(PathBuf::from("out.nsz")));
    }

    #[test]
    fn parses_compress_positional_output() {
        let h = Harness::parse_from(["bin", "compress", "game.nsp", "out.nsz"]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.input, PathBuf::from("game.nsp"));
        assert_eq!(c.output, Some(PathBuf::from("out.nsz")));
        assert!(c.output_flag.is_none());
    }

    #[test]
    fn output_flag_conflicts_with_positional_output() {
        let result =
            Harness::try_parse_from(["bin", "compress", "game.nsp", "out.nsz", "-o", "other.nsz"]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_decompress() {
        let h = Harness::parse_from(["bin", "decompress", "g.nsz"]);
        let NxCommands::Decompress(c) = h.cmd else {
            panic!("expected Decompress");
        };
        assert_eq!(c.input, PathBuf::from("g.nsz"));
        assert!(!c.conflict.force);
    }

    #[test]
    fn parses_compress_force() {
        let h = Harness::parse_from(["bin", "compress", "-f", "game.nsp"]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.force);
    }

    #[test]
    fn parses_verify() {
        let h = Harness::parse_from(["bin", "verify", "--keys", "k", "g.nsz"]);
        let NxCommands::Verify(c) = h.cmd else {
            panic!("expected Verify");
        };
        assert_eq!(c.keys, Some(PathBuf::from("k")));
        assert_eq!(c.input, PathBuf::from("g.nsz"));
    }

    #[test]
    fn parses_compress_recursive() {
        let h = Harness::parse_from(["bin", "compress", "-R", "roms"]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.recursive);
        assert!(c.output.is_none());
    }

    #[test]
    fn parses_verify_recursive() {
        let h = Harness::parse_from(["bin", "verify", "-R", "roms"]);
        let NxCommands::Verify(c) = h.cmd else {
            panic!("expected Verify");
        };
        assert!(c.recursive);
    }

    #[test]
    fn parses_compress_output_dir() {
        let h = Harness::parse_from(["bin", "compress", "--output-dir", "out", "game.nsp"]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.out.output_dir, Some(PathBuf::from("out")));
        assert!(c.output.is_none());
    }

    #[test]
    fn output_dir_conflicts_with_output() {
        let result = Harness::try_parse_from([
            "bin",
            "compress",
            "-o",
            "out.nsz",
            "--output-dir",
            "out",
            "game.nsp",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn decrypt_firmware_output_dir_conflicts_with_any_output() {
        for output in [&["fw.dnsp"][..], &["-o", "fw.dnsp"]] {
            let mut args = vec!["bin", "decrypt-firmware", "fw"];
            args.extend_from_slice(output);
            args.extend_from_slice(&["--output-dir", "out"]);
            assert!(Harness::try_parse_from(args).is_err());
        }
    }

    #[test]
    fn parses_compress_report_flag() {
        let h = Harness::parse_from(["bin", "compress", "game.nsp", "--report", "out.json"]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.batch.report, Some(PathBuf::from("out.json")));
    }

    #[test]
    fn parses_decompress_report_flag() {
        let h = Harness::parse_from(["bin", "decompress", "game.nsz", "--report", "out.csv"]);
        let NxCommands::Decompress(c) = h.cmd else {
            panic!("expected Decompress");
        };
        assert_eq!(c.batch.report, Some(PathBuf::from("out.csv")));
    }

    #[test]
    fn on_conflict_absent_is_none() {
        let h = Harness::parse_from(["bin", "compress", "game.nsp"]);
        let NxCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn parses_merge_multiple_inputs() {
        let h = Harness::parse_from(["bin", "merge", "a.nsp", "b.nsp", "c.nsp", "-o", "out.nsp"]);
        let NxCommands::Merge(c) = h.cmd else {
            panic!("expected Merge");
        };
        assert_eq!(
            c.inputs,
            vec![
                PathBuf::from("a.nsp"),
                PathBuf::from("b.nsp"),
                PathBuf::from("c.nsp"),
            ]
        );
        assert_eq!(c.output, Some(PathBuf::from("out.nsp")));
        assert!(c.format.is_none());
    }

    #[test]
    fn parses_merge_format_xci() {
        let h = Harness::parse_from(["bin", "merge", "base.xci", "upd.xci", "--format", "xci"]);
        let NxCommands::Merge(c) = h.cmd else {
            panic!("expected Merge");
        };
        assert_eq!(c.format.as_deref(), Some("xci"));
    }

    #[test]
    fn parses_merge_output_template() {
        let h = Harness::parse_from([
            "bin",
            "merge",
            "base.nsp",
            "upd.nsp",
            "--output-template",
            "{title} [{latestVersion}]",
        ]);
        let NxCommands::Merge(c) = h.cmd else {
            panic!("expected Merge");
        };
        assert_eq!(
            c.output_template.as_deref(),
            Some("{title} [{latestVersion}]")
        );
    }

    #[test]
    fn merge_output_template_conflicts_with_output() {
        let result = Harness::try_parse_from([
            "bin",
            "merge",
            "base.nsp",
            "--output-template",
            "{title}",
            "-o",
            "out.nsp",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_split_output_dir() {
        let h = Harness::parse_from(["bin", "split", "super.nsp", "--output-dir", "out"]);
        let NxCommands::Split(c) = h.cmd else {
            panic!("expected Split");
        };
        assert_eq!(c.input, PathBuf::from("super.nsp"));
        assert_eq!(c.output_dir, Some(PathBuf::from("out")));
    }
}
