use memmap2::Mmap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

const MAGIC_BYTES: u32 = 0x67726162;
const EXPECTED_HEADER_SIZE: u32 = 40;
const BIN_FORMAT_VERSION: u64 = 2;
const ADLER_MOD: u32 = 65521;

#[derive(Debug)]
pub struct MmappedFileSpec<'a> {
    _file_mapping: Mmap,
    pub strings: &'a str,
    pub data: Option<&'a [u8]>,
    pub bytecode: &'a [u8],
    pub help: Option<&'a [u8]>,
}

fn verify_adler32(bytes: &[u8], expected: u32) -> bool {
    let mut a: u32 = 1;
    let mut b: u32 = 0;

    for &byte in bytes {
        a = (a + byte as u32) % ADLER_MOD;
        b = (b + a) % ADLER_MOD;
    }

    let computed = (b << 16) | a;
    computed == expected
}

pub fn load_mmap(path: impl AsRef<Path>) -> Result<MmappedFileSpec<'static>, io::Error> {
    let file = File::open(path)?;
    let mmap = unsafe { Mmap::map(&file)? };

    // Set up our flat view of the file mapping
    let total_bytes = mmap.as_ref();
    let file_len = total_bytes.len();

    if file_len < 52 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "File too small to be valid",
        ));
    }

    let content_to_hash = &total_bytes[..file_len - 4];
    let checksum_bytes = &total_bytes[file_len - 4..];
    let expected_checksum = u32::from_le_bytes(checksum_bytes.try_into().unwrap());

    if !verify_adler32(content_to_hash, expected_checksum) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Inverted or corrupted file structure! Checksum mismatch.",
        ));
    }

    let magic = u32::from_le_bytes(total_bytes[0..4].try_into().unwrap());
    let header_len = u32::from_le_bytes(total_bytes[4..8].try_into().unwrap()) as usize;

    if magic != MAGIC_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid magic bytes",
        ));
    }

    let header_start = 8;
    let header_end = header_start + header_len;
    if header_end > file_len - 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Header length exceeds file size",
        ));
    }
    let header_bytes = &total_bytes[header_start..header_end];

    let version = u64::from_le_bytes(header_bytes[0..8].try_into().unwrap());
    if version > BIN_FORMAT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("binary format version {version} is newer than supported {BIN_FORMAT_VERSION}"),
        ));
    }

    let string_size = u64::from_le_bytes(header_bytes[8..16].try_into().unwrap()) as usize;
    let data_size = u64::from_le_bytes(header_bytes[16..24].try_into().unwrap()) as usize;
    let bytecode_size = u64::from_le_bytes(header_bytes[24..32].try_into().unwrap()) as usize;
    let help_size = u64::from_le_bytes(header_bytes[32..40].try_into().unwrap()) as usize;

    let mut cursor = header_end;

    if cursor + string_size + data_size + bytecode_size + help_size != file_len - 4 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Section sizes do not match total payload size",
        ));
    }

    // --- ZERO COPY EXTRACT: Fat pointers keep track of individual lengths ---

    // Slice exactly where string pool is bounded
    let string_raw = &total_bytes[cursor..cursor + string_size];
    let strings_borrow = std::str::from_utf8(string_raw)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8 strings pool"))?;
    cursor += string_size;

    // Slice exactly where the data payload is bounded
    let data_borrow = if data_size > 0 {
        Some(&total_bytes[cursor..cursor + data_size])
    } else {
        None
    };
    cursor += data_size;

    // Slice exactly where the bytecode instructions are bounded
    let bytecode_borrow = &total_bytes[cursor..cursor + bytecode_size];
    cursor += bytecode_size;

    // Slice exactly where the encoded help spec is bounded
    let help_borrow = if help_size > 0 {
        Some(&total_bytes[cursor..cursor + help_size])
    } else {
        None
    };

    // --- TRANSMUTE ZONE ---
    // We lift the local references safely to bind them to the MmappedFileSpec container.
    // Because the Mmap memory handle travels inside the exact same returned struct,
    // these slices will always point to stable, valid OS virtual memory locations.
    unsafe {
        let strings: &'static str = std::mem::transmute(strings_borrow);
        let data: Option<&'static [u8]> = std::mem::transmute(data_borrow);
        let bytecode: &'static [u8] = std::mem::transmute(bytecode_borrow);
        let help: Option<&'static [u8]> = std::mem::transmute(help_borrow);

        Ok(MmappedFileSpec {
            _file_mapping: mmap,
            strings,
            data,
            bytecode,
            help,
        })
    }
}

pub fn write<P: AsRef<Path>>(
    path: P,
    strings: &[u8],
    data: Option<&[u8]>,
    bytecode: &[u8],
    help: Option<&[u8]>,
) -> io::Result<()> {
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);

    let mut a: u32 = 1;
    let mut b: u32 = 0;

    let string_bytes = strings;
    let data_bytes = data.unwrap_or(&[]);
    let help_bytes = help.unwrap_or(&[]);

    let mut write_and_hash = |buf: &[u8], w: &mut BufWriter<File>| -> io::Result<()> {
        w.write_all(buf)?;
        for &byte in buf {
            a = (a + byte as u32) % ADLER_MOD;
            b = (b + a) % ADLER_MOD;
        }
        Ok(())
    };

    write_and_hash(&MAGIC_BYTES.to_le_bytes(), &mut writer)?;
    write_and_hash(&EXPECTED_HEADER_SIZE.to_le_bytes(), &mut writer)?;

    write_and_hash(&BIN_FORMAT_VERSION.to_le_bytes(), &mut writer)?;
    write_and_hash(&(string_bytes.len() as u64).to_le_bytes(), &mut writer)?;
    write_and_hash(&(data_bytes.len() as u64).to_le_bytes(), &mut writer)?;
    write_and_hash(&(bytecode.len() as u64).to_le_bytes(), &mut writer)?;
    write_and_hash(&(help_bytes.len() as u64).to_le_bytes(), &mut writer)?;

    write_and_hash(string_bytes, &mut writer)?;
    write_and_hash(data_bytes, &mut writer)?;
    write_and_hash(bytecode, &mut writer)?;
    write_and_hash(help_bytes, &mut writer)?;

    let final_checksum = (b << 16) | a;
    writer.write_all(&final_checksum.to_le_bytes())?;

    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::StringPool;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("barg-{name}-{}.bin", std::process::id()))
    }

    #[test]
    fn round_trips_all_sections() {
        let pool = StringPool::new(64);
        pool.push("forge");
        pool.push("build");

        let data = [1u8, 2, 3, 4];
        let bytecode = [0u8; 12];
        let help = b"help-spec-bytes";
        let path = temp_path("all-sections");

        write(&path, &pool.as_bytes(), Some(&data), &bytecode, Some(help)).unwrap();
        let loaded = load_mmap(&path).unwrap();

        assert_eq!(loaded.strings, "forgebuild");
        assert_eq!(loaded.data, Some(&data[..]));
        assert_eq!(loaded.bytecode, &bytecode[..]);
        assert_eq!(loaded.help, Some(&help[..]));

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn round_trips_without_help() {
        let pool = StringPool::new(64);
        pool.push("x");

        let path = temp_path("no-help");

        write(&path, &pool.as_bytes(), None, &[], None).unwrap();
        let loaded = load_mmap(&path).unwrap();

        assert_eq!(loaded.strings, "x");
        assert_eq!(loaded.data, None);
        assert_eq!(loaded.bytecode, &[]);
        assert_eq!(loaded.help, None);

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn round_trips_help_spec_section() {
        use crate::help_spec::HelpSpec;

        let spec = HelpSpec {
            program: "forge".to_string(),
            summary: Some("Build things".to_string()),
            help_enabled: true,
            subcommand_required: true,
            ..Default::default()
        };
        let encoded = spec.encode();

        let pool = StringPool::new(64);
        let path = temp_path("help-spec");

        write(&path, &pool.as_bytes(), None, &[], Some(&encoded)).unwrap();
        let loaded = load_mmap(&path).unwrap();
        let decoded = HelpSpec::decode(loaded.help.unwrap()).unwrap();

        assert_eq!(decoded, spec);

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn rejects_corrupted_checksum() {
        let pool = StringPool::new(64);
        pool.push("x");

        let path = temp_path("corrupt");
        write(&path, &pool.as_bytes(), None, &[], None).unwrap();

        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        std::fs::write(&path, &bytes).unwrap();

        assert!(load_mmap(&path).is_err());

        std::fs::remove_file(&path).unwrap();
    }
}
