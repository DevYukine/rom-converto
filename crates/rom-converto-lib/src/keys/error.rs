//! Errors raised while finding and reading key files.

use std::path::PathBuf;

use thiserror::Error;

/// Errors from reading a key file or a disc key list.
#[derive(Debug, Error)]
pub enum KeysError {
    /// The named key file does not exist.
    #[error("key file {} not found", .0.display())]
    Missing(PathBuf),

    /// The key file exists but could not be read.
    #[error("cannot read key file {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The file is over the 16 MiB cap for key files.
    #[error("{} is larger than 16 MiB, too large for a key file", .0.display())]
    TooLarge(PathBuf),

    /// A line is neither blank, a comment, a section header nor `name = value`.
    #[error("{} line {line}: expected `name = hex`", path.display())]
    Syntax { path: PathBuf, line: usize },

    /// A known entry does not hold the right number of hex bytes.
    #[error("{} line {line}: {name} does not hold the right number of hex bytes", path.display())]
    BadValue {
        path: PathBuf,
        line: usize,
        name: String,
    },

    /// A known entry holds a value other than the key rom-converto expects.
    #[error("{}: {name} is not the key rom-converto expects", path.display())]
    WrongKey { path: PathBuf, name: String },

    /// An entry can only be used together with another one the file lacks.
    #[error("{}: {name} needs {needs}", path.display())]
    Needs {
        path: PathBuf,
        name: String,
        needs: &'static str,
    },

    /// The file holds no key rom-converto uses.
    #[error("{} holds no key rom-converto uses; pass a disc key with --key", .0.display())]
    NoKeys(PathBuf),

    /// The file holds only Switch keys, which the operation does not read.
    #[error("{} holds only Switch keys, which this operation does not use", .0.display())]
    SwitchOnly(PathBuf),

    /// The file holds console keys, but none for the console being processed.
    #[error("{} holds no {console} keys", path.display())]
    NoKeysFor {
        path: PathBuf,
        console: &'static str,
    },

    /// The file is not in a key file format rom-converto reads.
    #[error("{} is not a key file rom-converto reads; pass a disc key with --key", .0.display())]
    Unrecognized(PathBuf),
}
