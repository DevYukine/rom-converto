use crate::commands::info_command::InfoCommand;
use crate::commands::{
    BatchArgs, ConflictArgs, ConflictPolicyArg, KeysArgs, OutputArgs, SourceArgs,
};
use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

use crate::commands::support::{ALL_IMAGE_EXTS, DispatchCtx, require_input, save_ctr_icon};
use crate::util::{WriteDecision, ensure_input_exists, resolve_policy};
use crate::{batch, dry_run, info_print};
use anyhow::Result;
use rom_converto_lib::keys::console::{Console, prepare};
use rom_converto_lib::nintendo::ctr::generate_ticket_from_cdn;
use rom_converto_lib::nintendo::ctr::seed::SeedSource;
use rom_converto_lib::nintendo::ctr::verify::{
    CtrVerifyOptions, CtrVerifyResult, VERIFY_EXTS, verify_ctr, verify_ctr_batch,
};
use rom_converto_lib::runner::models::{RunOptions, WupTitleInputOption};
use rom_converto_lib::util::{CancelToken, ConflictPolicy, FileStatus};

/// Commands specific to CTR (3DS) formats
#[derive(Subcommand, Debug, Eq, PartialEq)]
pub enum CtrCommands {
    CdnToCia(CdnToCiaCommand),
    GbaToCia(GbaToCiaCommand),
    GenerateCdnTicket(GenerateCdnTicketCommand),
    Decrypt(DecryptCommand),
    Encrypt(EncryptCommand),
    Compress(CompressRomCommand),
    Decompress(DecompressRomCommand),
    Verify(VerifyCommand),
    Convert(ConvertCommand),
    Bundle(BundleCommand),
    Unbundle(UnbundleCommand),
    Info(InfoCommand),
}

/// Convert CDN content to CIA format
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert CDN content to CIA format\n\nNote: By default the output CIA file is encrypted, if you want to decrypt it after conversion, use the --decrypt flag\nYou can also use the --compress flag to compress the CIA into Z3DS format (.zcia) after conversion, this requires the CIA to be decrypted first",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto ctr cdn-to-cia ./cdn-content\n  Explicit output: rom-converto ctr cdn-to-cia ./cdn-content game.cia\n  Archive:         rom-converto ctr cdn-to-cia ./game.zip\n  Whole folder:    rom-converto ctr cdn-to-cia -R ./cdn-dumps --output-dir ./cia\n"
)]
pub struct CdnToCiaCommand {
    /// Path to the CDN content directory, or a zip, 7z, tar, or rar archive holding one CDN title
    #[arg(value_name = "CDN_DIR")]
    pub cdn_dir: PathBuf,

    /// Output CIA file path, defaults to the folder or archive name with .cia extension
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output CIA file path, defaults to the folder or archive name with .cia extension
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    /// Write output into this directory using the derived filename. Created if missing. Works with --recursive
    #[arg(long = "output-dir", value_name = "DIR", conflicts_with_all = ["output", "output_flag"])]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE", conflicts_with_all = ["output", "output_flag"],
        help = output_template_help!(joined)
    )]
    pub output_template: Option<String>,

    /// Clean up after conversion by removing the original CDN files. An archive is removed only when it holds nothing but the title; a multi-volume rar set is always kept
    #[arg(long, short = 'C', default_value = "false")]
    pub cleanup: bool,

    /// Convert each title folder and each CDN title archive (zip, 7z, tar, rar) directly inside CDN_DIR to its own CIA file
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    /// Generate a ticket when the title has none. A folder gets the ticket file; an archive is left unchanged
    #[arg(long, short = 'T', default_value = "false")]
    pub ensure_ticket_exists: bool,

    /// Decrypt the CIA file after conversion, useful for emulators like Azahar
    #[arg(long, short = 'D', default_value = "false")]
    pub decrypt: bool,

    /// Compress the CIA file into Z3DS format (.zcia) after conversion, requires the CIA to be decrypted
    #[arg(long, short = 'Z', default_value = "false")]
    pub compress: bool,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// 3DS seed database (seeddb.bin) to use with --decrypt instead of searching for one
    #[arg(long, value_name = "FILE")]
    pub seeddb: Option<PathBuf>,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// How a GBA cartridge stores its save
#[derive(ValueEnum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveTypeArg {
    /// No save
    None,
    /// EEPROM, 512 bytes
    #[value(name = "eeprom-4k")]
    Eeprom4k,
    /// EEPROM, 8 KiB
    #[value(name = "eeprom-64k")]
    Eeprom64k,
    /// SRAM, 32 KiB
    Sram,
    /// Flash, 64 KiB
    #[value(name = "flash-512k")]
    Flash512k,
    /// Flash, 128 KiB
    #[value(name = "flash-1m")]
    Flash1m,
}

impl SaveTypeArg {
    fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Eeprom4k => "eeprom-4k",
            Self::Eeprom64k => "eeprom-64k",
            Self::Sram => "sram",
            Self::Flash512k => "flash-512k",
            Self::Flash1m => "flash-1m",
        }
    }
}

/// Convert a GBA ROM to a 3DS Virtual Console CIA
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert a GBA ROM to a 3DS Virtual Console CIA\n\n\
Writes a .cia that installs the game as a title on the HOME Menu and runs it on the GBA hardware \
inside the 3DS. It needs a 3DS with custom firmware.\n\n\
The save type and the real-time clock are detected from the ROM. If a game does not save or its \
clock does not run, set them with --save-type and --rtc.\n\n\
The title ID comes from the ROM content, so the same ROM always gets the same ID. A changed ROM, \
such as an updated hack, gets another ID and installs as a separate title without a save. Pass the \
old ID with --title-id to replace the installed title instead. rom-converto ctr info prints the \
title ID of a CIA.\n\n\
Back up the save before you replace an installed title. FBI deletes the old title together with its \
save. GodMode9 keeps the save if the save type stays the same.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto ctr gba-to-cia game.gba\n  Title and icon:  rom-converto ctr gba-to-cia game.gba --title \"My Game\" --icon icon.png\n  Updated hack:    rom-converto ctr gba-to-cia hack-v2.gba --title-id 0004000000123400\n  Whole folder:    rom-converto ctr gba-to-cia -R ./roms --output-dir ./cia\n"
)]
pub struct GbaToCiaCommand {
    /// Input GBA ROM path, or a directory when --recursive is set (.gba)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output CIA file path, defaults to the input path with .cia extension (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output CIA file path, defaults to the input path with .cia extension (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Convert every .gba found in the INPUT directory and its subdirectories
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    #[command(flatten)]
    pub batch: BatchArgs,

    /// How the cartridge stores its save. Detected from the ROM when omitted
    #[arg(long = "save-type", value_enum, value_name = "TYPE")]
    pub save_type: Option<SaveTypeArg>,

    /// Give the game a real-time clock, which needs a flash save type. Detected from the ROM when omitted. Bare flag or =true enables; =false disables, overriding the detection
    #[arg(long, require_equals = true, default_missing_value = "true", num_args = 0..=1)]
    pub rtc: Option<bool>,

    /// Title shown on the HOME Menu, defaults to the input file name. Cannot be combined with --recursive
    #[arg(long, value_name = "TITLE", conflicts_with = "recursive")]
    pub title: Option<String>,

    /// Title ID as 16 hex digits, such as 0004000000123400. Defaults to one made from the ROM content. Cannot be combined with --recursive
    #[arg(long = "title-id", value_name = "ID", conflicts_with = "recursive")]
    pub title_id: Option<String>,

    /// PNG or JPEG the HOME Menu shows as the icon, in place of the built-in one; fitted to 48x48
    #[arg(long, value_name = "IMAGE")]
    pub icon: Option<PathBuf>,

    /// PNG or JPEG the top screen shows while the title is selected, in place of the built-in one; fitted to 256x128
    #[arg(long, value_name = "IMAGE")]
    pub banner: Option<PathBuf>,

    #[command(flatten)]
    pub conflict: ConflictArgs,
}

/// Generate a Ticket file from CDN content
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Generate a Ticket file from CDN content\n\nThis Ticket file is not official from Nintendo: it has non-important data like the console ID set to null. A CIA file built with this ticket will not work on a stock 3DS, but works fine on emulators or a 3DS with custom firmware.",
    after_long_help = "EXAMPLES:\n  Default name: rom-converto ctr generate-cdn-ticket ./cdn-content\n  Custom name:  rom-converto ctr generate-cdn-ticket ./cdn-content my-ticket.tik\n"
)]
pub struct GenerateCdnTicketCommand {
    /// Path to the CDN content directory
    #[arg(value_name = "CDN_DIR")]
    pub cdn_dir: PathBuf,

    /// Output Ticket file path
    #[arg(value_name = "OUTPUT", default_value = "ticket.tik")]
    pub output: PathBuf,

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

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Decrypt an encrypted 3DS ROM file
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Decrypt an encrypted 3DS ROM file\n\nSupported input formats: .cia, .3ds, .cci, .cxi\nThe format is auto-detected from the file contents.\n\nIf OUTPUT is omitted the decrypted file is written next to the input as <name>.decrypted.<ext>.\n\nUse --recursive/-R to point INPUT at a directory and decrypt every matching file in it and its subdirectories; pass --max-depth N to limit the descent depth (1 = top level only). In batch mode OUTPUT is ignored and each decrypted file is written next to its source as <name>.decrypted.<ext>.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto ctr decrypt game.cia\n  Explicit output: rom-converto ctr decrypt game.3ds game.decrypted.3ds\n  Whole folder:    rom-converto ctr decrypt -R ./roms --output-dir ./decrypted\n"
)]
pub struct DecryptCommand {
    /// Input ROM file path, or a directory when --recursive is set (.cia, .3ds, .cci, or .cxi)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output decrypted file path, defaults to <name>.decrypted.<ext> next to the input (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output decrypted file path, defaults to <name>.decrypted.<ext> next to the input (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Process all matching files in INPUT and its subdirectories
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// 3DS seed database (seeddb.bin) to use instead of searching for one
    #[arg(long, value_name = "FILE")]
    pub seeddb: Option<PathBuf>,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Encrypt a decrypted 3DS ROM file
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Encrypt a decrypted 3DS ROM file\n\nSupported input formats: .cia, .3ds, .cci, .cxi\nThe format is auto-detected from the file contents.\n\nIf OUTPUT is omitted the encrypted file is written next to the input as <name>.encrypted.<ext>.\n\nUse --recursive/-R to point INPUT at a directory and encrypt every matching file in it and its subdirectories; pass --max-depth N to limit the descent depth (1 = top level only). In batch mode OUTPUT is ignored and each encrypted file is written next to its source as <name>.encrypted.<ext>.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto ctr encrypt game.decrypted.cia\n  Explicit output: rom-converto ctr encrypt game.decrypted.3ds game.encrypted.3ds\n  Whole folder:    rom-converto ctr encrypt -R ./roms --output-dir ./encrypted\n"
)]
pub struct EncryptCommand {
    /// Input decrypted ROM file path, or a directory when --recursive is set (.cia, .3ds, .cci, or .cxi)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output encrypted file path, defaults to <name>.encrypted.<ext> next to the input (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output encrypted file path, defaults to <name>.encrypted.<ext> next to the input (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Process all matching files in INPUT and its subdirectories
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// 3DS seed database (seeddb.bin) to use instead of searching for one
    #[arg(long, value_name = "FILE")]
    pub seeddb: Option<PathBuf>,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Compress a 3DS ROM to the Z3DS format
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Compress a 3DS ROM to the Z3DS format\n\nSupported input formats: .cia, .cci, .3ds, .cxi, .3dsx\nOutput extensions: .zcia, .zcci, .zcxi, .z3dsx\n\nNote: encrypted ROMs are refused since they barely compress. Pass --decrypt to decrypt them first through a temp file next to the output.\n\nUse --recursive/-R to point INPUT at a directory and compress every matching file in it and its subdirectories; pass --max-depth N to limit the descent depth (1 = top level only). In batch mode OUTPUT is ignored and each output is written next to its source.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto ctr compress game.cia\n  Explicit output: rom-converto ctr compress game.3ds game.z3ds\n  Encrypted ROM:   rom-converto ctr compress --decrypt game.cia\n  Whole folder:    rom-converto ctr compress -R ./roms --output-dir ./z3ds\n"
)]
pub struct CompressRomCommand {
    /// Input ROM file path, or a directory when --recursive is set (.cia, .cci, .3ds, .cxi, or .3dsx)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output file path, defaults to the input path with the extension prefixed by "z" (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output file path, defaults to the input path with the extension prefixed by "z" (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Zstd compression level (0 = library default, 22 = maximum ratio). Higher levels produce smaller output at the cost of compression time. Defaults to the library default when unset
    #[arg(short = 'l', long = "level", value_name = "LEVEL", value_parser = clap::value_parser!(i32).range(0..=22))]
    pub level: Option<i32>,

    /// Process all matching files in INPUT and its subdirectories
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    /// Compress an encrypted ROM anyway, even though it barely compresses. Use --decrypt to decrypt it first instead. With --decrypt, a ROM that cannot be decrypted (no 3DS keys, or the decrypt fails) is compressed as is, with a warning, instead of failing
    #[arg(long = "allow-encrypted", default_value_t = false)]
    pub allow_encrypted: bool,

    /// Decrypt an encrypted ROM first (into a temp file next to the output, which needs free space for one more copy of the ROM), then compress it. An already decrypted ROM is compressed directly
    #[arg(long, default_value_t = false)]
    pub decrypt: bool,

    /// 3DS seed database (seeddb.bin) to use instead of searching for one. Used with --decrypt
    #[arg(long, value_name = "FILE", requires = "decrypt")]
    pub seeddb: Option<PathBuf>,

    #[command(flatten)]
    pub keys: KeysArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Decompress a Z3DS file back to the original ROM format
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Decompress a Z3DS file back to the original ROM format\n\nSupported input formats: .zcia, .zcci, .zcxi, .z3dsx\nOutput extensions: .cia, .cci, .cxi, .3dsx\n\nUse --recursive/-R to point INPUT at a directory and decompress every matching file in it and its subdirectories; pass --max-depth N to limit the descent depth (1 = top level only). In batch mode OUTPUT is ignored and each output is written next to its source.",
    after_long_help = "EXAMPLES:\n  Single file:     rom-converto ctr decompress game.zcia\n  Explicit output: rom-converto ctr decompress game.z3ds game.3ds\n  Whole folder:    rom-converto ctr decompress -R ./z3ds --output-dir ./roms\n"
)]
pub struct DecompressRomCommand {
    /// Input Z3DS file path, or a directory when --recursive is set (.zcia, .zcci, .zcxi, or .z3dsx)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output file path, defaults to the input path with the "z" prefix removed (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output file path, defaults to the input path with the "z" prefix removed (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Process all matching files in INPUT and its subdirectories
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    #[command(flatten)]
    pub source: SourceArgs,
}

/// Convert between CIA and CCI/3DS formats
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Convert between CIA and CCI/3DS formats\n\nDirection is auto-detected from the INPUT extension:\n  .cia       -> .3ds (CCI / NCSD)\n  .3ds, .cci -> .cia\n\nCCI/3DS to CIA produces an unsigned CIA with a zero title key, compatible with CFW (Luma3DS) and emulators (Citra/Lime3DS/Azahar). Not installable on stock 3DS.\n\nUse --recursive/-R to point INPUT at a directory and convert every matching file in it and its subdirectories; pass --max-depth N to limit the descent depth (1 = top level only). In batch mode OUTPUT is ignored and each output is written next to its source with the opposite extension.\n\nA CCI/3DS output is padded with 0xFF up to the next power of two cartridge size (128 MiB at least), the same layout as a real cart dump. Pass --trim to stop after the last partition instead; the header keeps the full card size, the same shape as a trimmed cart dump.",
    after_long_help = "EXAMPLES:\n  CIA to 3DS:      rom-converto ctr convert game.cia\n  Trimmed 3DS:     rom-converto ctr convert game.cia --trim\n  Explicit output: rom-converto ctr convert game.3ds game.cia\n  Whole folder:    rom-converto ctr convert -R ./roms --output-dir ./converted\n"
)]
pub struct ConvertCommand {
    /// Input ROM file path, or a directory when --recursive is set (.cia, .3ds, or .cci)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Output file path, defaults to the input path with the converted extension (ignored with --recursive)
    #[arg(value_name = "OUTPUT")]
    pub output: Option<PathBuf>,

    /// Output file path, defaults to the input path with the converted extension (ignored with --recursive)
    #[arg(
        short = 'o',
        long = "output",
        value_name = "OUTPUT",
        conflicts_with = "output"
    )]
    pub output_flag: Option<PathBuf>,

    #[command(flatten)]
    pub out: OutputArgs,

    /// Process all matching files in INPUT and its subdirectories
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    /// Stop the CCI/3DS output after the last partition instead of padding it to the next cartridge size (ignored for CIA output)
    #[arg(long, default_value = "false")]
    pub trim: bool,

    #[command(flatten)]
    pub conflict: ConflictArgs,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Bundle 3DS ROM members into one Azahar bundle file
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Bundle 3DS ROM members into one Azahar bundle file\n\nMembers are one CCI/3DS or CXI ROM (or their Z3DS variants .zcci/.zcxi) plus CIA/ZCIA files (updates, DLC, system titles), 50 members in total. The output extension follows the main ROM: .bcci for CCI/3DS, .bcxi for CXI, or .bcia when there is no main ROM.\n\nAzahar simulates the bundled CIAs as installed and boots the main ROM, so a game and its update and DLC load from a single file.\n\nEncrypted members are refused: decrypt them first with rom-converto ctr decrypt.\n\nIf OUTPUT is omitted the bundle is written next to the main ROM as <main ROM name>.bcci (or .bcxi / .bcia).",
    after_long_help = "EXAMPLES:\n  Game plus extras: rom-converto ctr bundle game.cci update.cia dlc.cia\n  Z3DS members:     rom-converto ctr bundle game.zcci update.zcia -o game.bcci\n  CIAs only:        rom-converto ctr bundle update.cia dlc.cia (writes update.bcia)\n"
)]
pub struct BundleCommand {
    /// Member ROM files: one CCI/3DS or CXI main ROM (optional) plus CIA/ZCIA files, 50 members in total
    #[arg(required = true, num_args = 1.., value_name = "INPUT")]
    pub inputs: Vec<PathBuf>,

    /// Output bundle file path; must end in the bundle extension the member set produces (.bcci, .bcxi, or .bcia). Defaults to <main ROM name>.bcci (or .bcxi / .bcia) next to the main ROM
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

    #[command(flatten)]
    pub conflict: ConflictArgs,
}

/// Extract every member of an Azahar bundle into a directory
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Extract every member of an Azahar bundle file into a directory\n\nSupported input formats: .bcia, .bcci, .bcxi\nEach member is written to the output directory under its own name.\n\nIf --output-dir is omitted the members are extracted to <input name>_unbundled next to the input.",
    after_long_help = "EXAMPLES:\n  Default dir:  rom-converto ctr unbundle game.bcci\n  Explicit dir: rom-converto ctr unbundle game.bcci --output-dir ./members\n"
)]
pub struct UnbundleCommand {
    /// Input bundle file path (.bcia, .bcci, or .bcxi)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Directory to write the members into. Created if missing. Defaults to <input's name>_unbundled next to the input
    #[arg(long = "output-dir", value_name = "DIR")]
    pub output_dir: Option<PathBuf>,

    #[arg(
        long = "output-template", value_name = "TEMPLATE",
        help = output_template_help!(folder)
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
}

/// Verify CTR ROM file integrity and legitimacy
#[derive(Parser, Debug, Clone, Eq, PartialEq)]
#[command(
    long_about = "Verify a CTR ROM file's integrity by checking hashes and signatures\n\nSupported formats: .cia, .3ds, .cci, .cxi, .zcia, .zcci, .zcxi\n\nFor .cia files, classifies as:\n  - Legit: Both ticket and TMD signatures verify through Nintendo's cert chain\n  - Piratelegit: TMD signature verifies but ticket is forged\n  - Standard: Neither signature verifies\n\nFor .3ds/.cci files, verifies NCCH partition hashes (ExeFS, RomFS, ExHeader)\nCompressed Z3DS files are decompressed automatically before verification\n\nUse --recursive/-R to point INPUT at a directory and verify every matching file in it and its subdirectories; pass --max-depth N to limit the descent depth (1 = top level only). The command prints one line per file and a final tally.",
    after_long_help = "EXAMPLES:\n  Single file:  rom-converto ctr verify game.cia\n  Full check:   rom-converto ctr verify game.cia --full\n  Whole folder: rom-converto ctr verify -R ./roms\n"
)]
pub struct VerifyCommand {
    /// Input ROM file path, or a directory when --recursive is set (.cia, .3ds, .cci, .cxi, .zcia, .zcci, .zcxi)
    #[arg(value_name = "INPUT")]
    pub input: PathBuf,

    /// Also verify content hashes against the TMD (CIA only, slower)
    #[arg(
        long = "full",
        visible_alias = "verify-content",
        default_value_t = false
    )]
    pub verify_content: bool,

    /// Process all matching files in INPUT and its subdirectories
    #[arg(long, short = 'R', default_value = "false")]
    pub recursive: bool,

    /// Maximum directory depth when --recursive is set. 1 = top level only. Omit for unlimited
    #[arg(long = "max-depth", value_name = "N", requires = "recursive")]
    pub max_depth: Option<usize>,

    #[command(flatten)]
    pub keys: KeysArgs,
}

/// Runs one `ctr` subcommand.
pub async fn run(command: CtrCommands, ctx: DispatchCtx<'_>) -> Result<()> {
    let DispatchCtx {
        progress,
        total_progress,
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
        CtrCommands::CdnToCia(cmd) => {
            require_input(&cmd.cdn_dir, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.cleanup = Some(cmd.cleanup);
            options.ensure_ticket_exists = Some(cmd.ensure_ticket_exists);
            options.decrypt = Some(cmd.decrypt);
            options.compress = Some(cmd.compress);
            options.seeddb = cmd.seeddb;
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "ctr.cdn_to_cia",
                cmd.cdn_dir,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        CtrCommands::GbaToCia(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.batch.max_depth,
                report: cmd.batch.report,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.save_type = cmd.save_type.map(|arg| arg.as_str().to_string());
            options.rtc = cmd.rtc;
            options.title = cmd.title;
            options.title_id = cmd.title_id;
            options.icon = cmd.icon;
            options.banner = cmd.banner;
            batch::run(
                &run,
                "ctr.gba_to_cia",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        CtrCommands::GenerateCdnTicket(cmd) => {
            ensure_input_exists(&cmd.cdn_dir)?;
            prepare(
                cmd.keys.keys.as_deref(),
                Some(&cmd.cdn_dir),
                Some(Console::N3ds),
            )?;
            if let Some(output_template) = cmd.output_template {
                let mut options = RunOptions::from(batch::Common {
                    recursive: false,
                    output_dir: cmd.output_dir,
                    output_template: Some(output_template),
                    max_depth: None,
                    report: None,
                    policy: ConflictPolicy::Error,
                    skip_space_check,
                });
                options.keys = cmd.keys.keys;
                batch::run(&run, "ctr.generate_cdn_ticket", cmd.cdn_dir, None, options).await?;
                return Ok(());
            }
            if dry_run {
                let decision = WriteDecision::Write(cmd.output.clone());
                return dry_run::single(
                    "generate ticket",
                    &cmd.cdn_dir,
                    &cmd.output,
                    &decision,
                    None,
                    None,
                    None,
                );
            }
            generate_ticket_from_cdn(&cmd.cdn_dir, &cmd.output, &CancelToken::new()).await?
        }
        CtrCommands::Decrypt(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.max_depth,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.seeddb = cmd.seeddb;
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "ctr.decrypt",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        CtrCommands::Encrypt(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.max_depth,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.seeddb = cmd.seeddb;
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "ctr.encrypt",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        CtrCommands::Compress(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.max_depth,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.level = cmd.level;
            options.allow_encrypted = Some(cmd.allow_encrypted);
            options.decrypt = Some(cmd.decrypt);
            options.seeddb = cmd.seeddb;
            options.keys = cmd.keys.keys;
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "ctr.compress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        CtrCommands::Decompress(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.max_depth,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            cmd.source.apply(&mut options);
            batch::run(
                &run,
                "ctr.decompress",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        CtrCommands::Convert(cmd) => {
            require_input(&cmd.input, cmd.recursive)?;
            let mut options = RunOptions::from(batch::Common {
                recursive: cmd.recursive,
                output_dir: cmd.out.output_dir,
                output_template: cmd.out.output_template,
                max_depth: cmd.max_depth,
                report: None,
                policy: resolve_policy(
                    cmd.conflict.on_conflict,
                    cmd.conflict.force,
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.trim = Some(cmd.trim);
            options.keys = cmd.keys.keys;
            batch::run(
                &run,
                "ctr.convert",
                cmd.input,
                cmd.output_flag.or(cmd.output),
                options,
            )
            .await?;
        }
        CtrCommands::Bundle(cmd) => {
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
                    ConflictPolicy::Error,
                ),
                skip_space_check,
            });
            options.inputs = Some(
                cmd.inputs
                    .iter()
                    .cloned()
                    .map(WupTitleInputOption::Path)
                    .collect(),
            );
            let first = cmd.inputs[0].clone();
            let response = batch::run(&run, "ctr.bundle", first, cmd.output, options).await?;
            if let Some(record) = response.records.first()
                && record.status == FileStatus::Ok
            {
                log::info!("wrote {}", record.output_path);
            }
        }
        CtrCommands::Unbundle(cmd) => {
            ensure_input_exists(&cmd.input)?;
            let options = RunOptions::from(batch::Common {
                recursive: false,
                output_dir: cmd.output_dir,
                output_template: cmd.output_template,
                max_depth: None,
                report: None,
                policy: resolve_policy(cmd.on_conflict, cmd.force, ConflictPolicy::Error),
                skip_space_check,
            });
            let response = batch::run(&run, "ctr.unbundle", cmd.input, None, options).await?;
            if response.records.iter().any(|r| r.status == FileStatus::Ok) {
                log::info!("{}", response.message);
            }
        }
        CtrCommands::Verify(cmd) => {
            // A recursive run reads key files beside the folder, not beside each file.
            prepare(
                cmd.keys.keys.as_deref(),
                Some(&cmd.input),
                Some(Console::N3ds),
            )?;
            let opts = CtrVerifyOptions {
                verify_content_hashes: cmd.verify_content,
            };
            if cmd.recursive {
                if !cmd.input.is_dir() {
                    anyhow::bail!(
                        "INPUT must be a directory when --recursive is set: {}",
                        cmd.input.display()
                    );
                }
                let summary = verify_ctr_batch(
                    &cmd.input,
                    &opts,
                    &progress,
                    &total_progress,
                    cmd.max_depth,
                    &CancelToken::new(),
                )
                .await?;
                log::info!(
                    "Verified {} files: {} OK, {} failed",
                    summary.total,
                    summary.ok,
                    summary.failed
                );
                if summary.failed > 0 {
                    anyhow::bail!("verification failed");
                }
            } else {
                ensure_input_exists(&cmd.input)?;
                let resolved =
                    rom_converto_lib::util::resolve_input(&cmd.input, VERIFY_EXTS, &cancel)?;
                let result =
                    verify_ctr(resolved.path(), &opts, &progress, &CancelToken::new()).await?;
                match &result {
                    CtrVerifyResult::Cia(cia) => {
                        log::info!("Format: CIA");
                        log::info!("Legitimacy: {}", cia.legitimacy);
                        if cia.compressed {
                            log::info!("Compressed: yes");
                        }
                        for line in &cia.details {
                            log::info!("  {line}");
                        }
                    }
                    CtrVerifyResult::Ncsd(ncsd) => {
                        log::info!("Format: NCSD");
                        log::info!("Title ID: {}", ncsd.title_id);
                        if ncsd.compressed {
                            log::info!("Compressed: yes");
                        }
                        for line in &ncsd.details {
                            log::info!("  {line}");
                        }
                        for part in &ncsd.partitions {
                            log::info!(
                                "  Partition {} ({}): {}",
                                part.index,
                                part.name,
                                if part.ncch_magic_valid {
                                    "NCCH OK"
                                } else {
                                    "NCCH INVALID"
                                }
                            );
                            for line in &part.details {
                                log::info!("    {line}");
                            }
                        }
                    }
                }
                if !result.ok() {
                    anyhow::bail!("verification failed");
                }
            }
        }
        CtrCommands::Info(cmd) => {
            let input = cmd.prepared_input(Some(Console::N3ds))?;
            let resolved = rom_converto_lib::util::resolve_input(input, ALL_IMAGE_EXTS, &cancel)?;
            let seeds = SeedSource::new(input, cmd.seeddb.clone())?;
            let info = rom_converto_lib::nintendo::ctr::info::read_info(resolved.path(), &seeds)?;
            if let Some(dir) = &cmd.save_icon {
                save_ctr_icon(&info, dir)?;
            }
            info_print::print(&rom_converto_lib::info::InfoResult::Ctr(info), cmd.json)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::ConflictPolicyArg;
    use rom_converto_lib::nintendo::ctr::convert::GbaSaveType;

    #[derive(Parser, Debug)]
    struct Harness {
        #[command(subcommand)]
        cmd: CtrCommands,
    }

    #[test]
    fn output_flag_overrides_positional() {
        let h = Harness::parse_from(["bin", "decrypt", "game.cia", "-o", "out.cia"]);
        let CtrCommands::Decrypt(c) = h.cmd else {
            panic!("expected Decrypt");
        };
        assert_eq!(c.input, PathBuf::from("game.cia"));
        assert_eq!(c.output, None);
        assert_eq!(c.output_flag, Some(PathBuf::from("out.cia")));
    }

    #[test]
    fn output_flag_conflicts_with_positional() {
        let result =
            Harness::try_parse_from(["bin", "decrypt", "game.cia", "pos.cia", "-o", "flag.cia"]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_compress_force() {
        let h = Harness::parse_from(["bin", "compress", "game.cia", "-f"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.force);
    }

    #[test]
    fn parses_encrypt_output_dir() {
        let h = Harness::parse_from(["bin", "encrypt", "game.cia", "--output-dir", "out"]);
        let CtrCommands::Encrypt(c) = h.cmd else {
            panic!("expected Encrypt");
        };
        assert_eq!(c.out.output_dir, Some(PathBuf::from("out")));
        assert_eq!(c.output, None);
    }

    #[test]
    fn parses_compress_output_dir() {
        let h = Harness::parse_from(["bin", "compress", "game.cia", "--output-dir", "out"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.out.output_dir, Some(PathBuf::from("out")));
        assert_eq!(c.output, None);
    }

    #[test]
    fn parses_on_conflict_skip() {
        let h = Harness::parse_from(["bin", "compress", "game.cia", "--on-conflict", "skip"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.conflict.on_conflict, Some(ConflictPolicyArg::Skip));
    }

    #[test]
    fn parses_on_conflict_rename() {
        let h = Harness::parse_from(["bin", "compress", "game.cia", "--on-conflict", "rename"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.conflict.on_conflict, Some(ConflictPolicyArg::Rename));
    }

    #[test]
    fn force_still_accepted() {
        let h = Harness::parse_from(["bin", "compress", "game.cia", "-f"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.force);
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn force_and_on_conflict_conflict() {
        let result =
            Harness::try_parse_from(["bin", "compress", "game.cia", "-f", "--on-conflict", "skip"]);
        assert!(result.is_err());
    }

    #[test]
    fn on_conflict_absent_is_none() {
        let h = Harness::parse_from(["bin", "compress", "game.cia"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn parses_allow_encrypted() {
        let h = Harness::parse_from(["bin", "compress", "game.cia", "--allow-encrypted"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.allow_encrypted);
    }

    #[test]
    fn allow_encrypted_defaults_false() {
        let h = Harness::parse_from(["bin", "compress", "game.cia"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(!c.allow_encrypted);
    }

    #[test]
    fn parses_compress_decrypt() {
        let h = Harness::parse_from(["bin", "compress", "game.cia", "--decrypt"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.decrypt);
    }

    #[test]
    fn compress_decrypt_defaults_false() {
        let h = Harness::parse_from(["bin", "compress", "game.cia"]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(!c.decrypt);
    }

    #[test]
    fn compress_seeddb_requires_decrypt() {
        // is_err() alone would also pass while --seeddb is unknown, so pin the kind.
        let err =
            Harness::try_parse_from(["bin", "compress", "game.cia", "--seeddb", "seeddb.bin"])
                .expect_err("--seeddb must be refused without --decrypt");
        assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn parses_compress_seeddb_with_decrypt() {
        let h = Harness::parse_from([
            "bin",
            "compress",
            "game.cia",
            "--decrypt",
            "--seeddb",
            "seeddb.bin",
        ]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert_eq!(c.seeddb, Some(PathBuf::from("seeddb.bin")));
    }

    #[test]
    fn compress_decrypt_with_allow_encrypted() {
        let h = Harness::parse_from([
            "bin",
            "compress",
            "game.cia",
            "--decrypt",
            "--allow-encrypted",
        ]);
        let CtrCommands::Compress(c) = h.cmd else {
            panic!("expected Compress");
        };
        assert!(c.decrypt);
        assert!(c.allow_encrypted);
    }

    #[test]
    fn cdn_to_cia_recursive_parses_on_conflict() {
        let h = Harness::parse_from(["bin", "cdn-to-cia", "-R", "./cdn", "--on-conflict", "skip"]);
        let CtrCommands::CdnToCia(c) = h.cmd else {
            panic!("expected CdnToCia");
        };
        assert!(c.recursive);
        assert_eq!(c.conflict.on_conflict, Some(ConflictPolicyArg::Skip));
    }

    #[test]
    fn gba_to_cia_detects_by_default() {
        let h = Harness::parse_from(["bin", "gba-to-cia", "game.gba"]);
        let CtrCommands::GbaToCia(c) = h.cmd else {
            panic!("expected GbaToCia");
        };
        assert_eq!(c.input, PathBuf::from("game.gba"));
        assert_eq!(c.save_type, None);
        assert_eq!(c.rtc, None);
        assert_eq!(c.title, None);
        assert_eq!(c.title_id, None);
    }

    #[test]
    fn parses_gba_to_cia_options() {
        let h = Harness::parse_from([
            "bin",
            "gba-to-cia",
            "game.gba",
            "-o",
            "out.cia",
            "--save-type",
            "flash-1m",
            "--title",
            "My Game",
            "--title-id",
            "0004000000123400",
            "--icon",
            "icon.png",
            "--banner",
            "banner.jpg",
        ]);
        let CtrCommands::GbaToCia(c) = h.cmd else {
            panic!("expected GbaToCia");
        };
        assert_eq!(c.output, None);
        assert_eq!(c.output_flag, Some(PathBuf::from("out.cia")));
        assert_eq!(c.save_type, Some(SaveTypeArg::Flash1m));
        assert_eq!(c.title.as_deref(), Some("My Game"));
        assert_eq!(c.title_id.as_deref(), Some("0004000000123400"));
        assert_eq!(c.icon, Some(PathBuf::from("icon.png")));
        assert_eq!(c.banner, Some(PathBuf::from("banner.jpg")));
    }

    #[test]
    fn parses_gba_to_cia_rtc_on_and_off() {
        for (flag, rtc) in [("--rtc", true), ("--rtc=false", false)] {
            let h = Harness::parse_from(["bin", "gba-to-cia", flag, "game.gba"]);
            let CtrCommands::GbaToCia(c) = h.cmd else {
                panic!("expected GbaToCia");
            };
            assert_eq!(c.input, PathBuf::from("game.gba"));
            assert_eq!(c.rtc, Some(rtc));
        }
    }

    /// The runner parses the same spellings the flag accepts.
    #[test]
    fn save_type_values_match_the_library() {
        for arg in SaveTypeArg::value_variants() {
            let value = arg.to_possible_value().unwrap();
            assert_eq!(value.get_name(), arg.as_str());
            let parsed: GbaSaveType = arg.as_str().parse().unwrap();
            assert_eq!(parsed.as_str(), arg.as_str());
        }
    }

    #[test]
    fn output_dir_conflicts_with_output() {
        let result = Harness::try_parse_from([
            "bin",
            "compress",
            "game.cia",
            "pos.zcia",
            "--output-dir",
            "out",
        ]);
        assert!(result.is_err());
    }

    #[test]
    fn verify_full_and_alias() {
        let full = Harness::parse_from(["bin", "verify", "game.cia", "--full"]);
        let CtrCommands::Verify(c) = full.cmd else {
            panic!("expected Verify");
        };
        assert!(c.verify_content);

        let alias = Harness::parse_from(["bin", "verify", "game.cia", "--verify-content"]);
        let CtrCommands::Verify(c) = alias.cmd else {
            panic!("expected Verify");
        };
        assert!(c.verify_content);
    }

    #[test]
    fn parses_bundle_inputs_and_output() {
        let h = Harness::parse_from(["bin", "bundle", "a.cci", "b.cia", "-o", "out.bcci"]);
        let CtrCommands::Bundle(c) = h.cmd else {
            panic!("expected Bundle");
        };
        assert_eq!(
            c.inputs,
            vec![PathBuf::from("a.cci"), PathBuf::from("b.cia")]
        );
        assert_eq!(c.output, Some(PathBuf::from("out.bcci")));
        assert!(c.conflict.on_conflict.is_none());
    }

    #[test]
    fn bundle_requires_inputs() {
        let result = Harness::try_parse_from(["bin", "bundle"]);
        assert!(result.is_err());
    }

    #[test]
    fn parses_unbundle_output_dir() {
        let h = Harness::parse_from(["bin", "unbundle", "x.bcci", "--output-dir", "d"]);
        let CtrCommands::Unbundle(c) = h.cmd else {
            panic!("expected Unbundle");
        };
        assert_eq!(c.input, PathBuf::from("x.bcci"));
        assert_eq!(c.output_dir, Some(PathBuf::from("d")));
        assert!(c.on_conflict.is_none());
        assert!(!c.force);
    }

    #[test]
    fn unbundle_force_conflicts_with_on_conflict() {
        let result =
            Harness::try_parse_from(["bin", "unbundle", "x.bcci", "-f", "--on-conflict", "skip"]);
        assert!(result.is_err());
    }
}
