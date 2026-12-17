//! The trash of the machine, in the way the machine allows it.
//!
//! The `trash` crate can list the trash and put things back only on Linux
//! and on Windows. On macOS it can only throw things away: the trash of
//! macOS is a folder that the system keeps for itself, and there is no
//! safe way to read it or to empty it from a program.
//!
//! This module gives the rest of the program one way to ask for these
//! things, so the rest of the program does not have to know what the
//! machine can do. On macOS the answer is always that the trash cannot be
//! read, and the program says that in the place where it shows the trash.

use std::fmt;

/// The item that was thrown away.
///
/// The type is the one of the `trash` crate. It is there on every machine.
pub type Item = trash::TrashItem;

/// What is known about the size of an item.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub type Metadata = trash::TrashItemMetadata;

/// Something went wrong while the trash was read or changed.
#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// The list of the things that are in the trash.
///
/// On Linux and on Windows this is the list of the trash of the machine.
/// On macOS there is no such list to be had, so the answer is an error.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn list() -> Result<Vec<Item>, Error> {
    trash::os_limited::list().map_err(|error| Error(error.to_string()))
}

/// The size of an item in the trash.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn metadata(item: &Item) -> Result<Metadata, Error> {
    trash::os_limited::metadata(item).map_err(|error| Error(error.to_string()))
}

/// Put the given items back where they came from.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn restore_all<I>(items: I) -> Result<(), Error>
where
    I: IntoIterator<Item = Item>,
{
    trash::os_limited::restore_all(items).map_err(|error| Error(error.to_string()))
}

/// Delete the given items for good.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub fn purge_all<I>(items: I) -> Result<(), Error>
where
    I: IntoIterator<Item = Item>,
{
    trash::os_limited::purge_all(items).map_err(|error| Error(error.to_string()))
}

/// The list of the things that are in the trash.
///
/// On macOS the trash of the system cannot be read from a program, so the
/// answer is an error that says so.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn list() -> Result<Vec<Item>, Error> {
    Err(Error("the trash cannot be read on this system".to_string()))
}

/// The size of an item in the trash.
///
/// On macOS the trash of the system cannot be read from a program, so the
/// answer is an error that says so.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn metadata(_item: &Item) -> Result<trash::TrashItemMetadata, Error> {
    Err(Error("the trash cannot be read on this system".to_string()))
}

/// Put the given items back where they came from.
///
/// On macOS the trash of the system cannot be changed from a program, so
/// the answer is an error that says so.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn restore_all<I>(_items: I) -> Result<(), Error>
where
    I: IntoIterator<Item = Item>,
{
    Err(Error(
        "the trash cannot be changed on this system".to_string(),
    ))
}

/// Delete the given items for good.
///
/// On macOS the trash of the system cannot be changed from a program, so
/// the answer is an error that says so.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn purge_all<I>(_items: I) -> Result<(), Error>
where
    I: IntoIterator<Item = Item>,
{
    Err(Error(
        "the trash cannot be changed on this system".to_string(),
    ))
}
