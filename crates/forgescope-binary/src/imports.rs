//! Reads which functions a PE file imports, and where the pointers to them are.
//!
//! Code calls an imported function through its pointer, so the position of the
//! pointer is what connects a `call` with a name.

use object::LittleEndian as LE;
use object::read::pe::{ImageNtHeaders, Import, ImportThunkList, PeFile};

use crate::Symbol;

/// The imports up to the first one that makes no sense, for each of both tables.
/// The second one is for libraries that are only loaded when they are needed.
pub fn imports<Pe: ImageNtHeaders>(file: &PeFile<'_, Pe>, data: &[u8]) -> Vec<Symbol> {
    let mut found = Vec::new();
    // Both functions return `None` at the end and for a damaged table.
    let _ = normal(file, &mut found);
    let _ = delayed(file, data, &mut found);
    found
}

fn normal<Pe: ImageNtHeaders>(file: &PeFile<'_, Pe>, found: &mut Vec<Symbol>) -> Option<()> {
    let table = file.import_table().ok()??;
    for descriptor in table.descriptors().ok()? {
        let descriptor = descriptor.ok()?;
        let library = table.name(descriptor.name.get(LE)).ok()?;
        let pointers = descriptor.first_thunk.get(LE);
        // Some linkers only write the pointers, which contain the same.
        let names = match descriptor.original_first_thunk.get(LE) {
            0 => pointers,
            names => names,
        };
        let thunks = table.thunks(names).ok()?;
        let name = |thunk| table.import::<Pe>(thunk).ok();
        add::<Pe>(library, thunks, pointers, name, found)?;
    }
    Some(())
}

fn delayed<Pe: ImageNtHeaders>(
    file: &PeFile<'_, Pe>,
    data: &[u8],
    found: &mut Vec<Symbol>,
) -> Option<()> {
    let directories = file.data_directories();
    let table = directories.delay_load_import_table(data, &file.section_table());
    let table = table.ok()??;
    let mut descriptors = table.descriptors().ok()?;
    while let Some(descriptor) = descriptors.next().ok()? {
        let library = table.name(descriptor.dll_name_rva.get(LE)).ok()?;
        let thunks = table.thunks(descriptor.import_name_table_rva.get(LE));
        let pointers = descriptor.import_address_table_rva.get(LE);
        let name = |thunk| table.import::<Pe>(thunk).ok();
        add::<Pe>(library, thunks.ok()?, pointers, name, found)?;
    }
    Some(())
}

fn add<'data, Pe: ImageNtHeaders>(
    library: &[u8],
    mut thunks: ImportThunkList<'data>,
    pointers: u32,
    name: impl Fn(Pe::ImageThunkData) -> Option<Import<'data>>,
    found: &mut Vec<Symbol>,
) -> Option<()> {
    let size = size_of::<Pe::ImageThunkData>() as u64;
    let mut rva = u64::from(pointers);
    while let Some(thunk) = thunks.next::<Pe>().ok()? {
        let name = match name(thunk)? {
            Import::Name(_, name) => String::from_utf8_lossy(name).into_owned(),
            Import::Ordinal(number) => format!("#{number}"),
        };
        found.push(Symbol {
            name,
            library: String::from_utf8_lossy(library).into_owned(),
            rva: Some(rva),
        });
        rva += size;
    }
    Some(())
}
