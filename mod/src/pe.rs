//! Finding the title's import slots of `xapu.dll` in its mapped image.
//!
//! VODKA maps the title with the Windows loader from a prepared copy (`larp-image-<hash>.dll`) whose import
//! directory points at the empty terminator of the original descriptors (so that Windows binds nothing), then binds
//! the original slots itself. The descriptors are still there, just before that terminator; an image that was not
//! prepared (as in the tests) has its directory at the first descriptor instead. Both are walked here.

/// Read access to a mapped image by RVA.
pub trait Image {
    fn size(&self) -> u32;
    /// Copies `out.len()` bytes at `rva`; false if they are not all inside the image.
    fn read(&self, rva: u32, out: &mut [u8]) -> bool;

    fn u16(&self, rva: u32) -> Option<u16> {
        let mut b = [0; 2];
        self.read(rva, &mut b).then(|| u16::from_le_bytes(b))
    }
    fn u32(&self, rva: u32) -> Option<u32> {
        let mut b = [0; 4];
        self.read(rva, &mut b).then(|| u32::from_le_bytes(b))
    }
    fn u64(&self, rva: u32) -> Option<u64> {
        let mut b = [0; 8];
        self.read(rva, &mut b).then(|| u64::from_le_bytes(b))
    }
    /// An ASCII name of at most `max` bytes, NUL-terminated.
    fn name(&self, rva: u32, max: usize) -> Option<String> {
        let mut out = String::new();
        for i in 0..max as u32 {
            let mut b = [0; 1];
            if !self.read(rva.checked_add(i)?, &mut b) {
                return None;
            }
            match b[0] {
                0 => return (!out.is_empty()).then_some(out),
                c if c.is_ascii_graphic() => out.push(c as char),
                _ => return None,
            }
        }
        None
    }
}

/// An image as a byte slice (RVA = index), for the tests and for a copy.
impl Image for [u8] {
    fn size(&self) -> u32 {
        u32::try_from(self.len()).unwrap_or(u32::MAX)
    }
    fn read(&self, rva: u32, out: &mut [u8]) -> bool {
        let start = rva as usize;
        match self.get(start..start + out.len()) {
            Some(b) => {
                out.copy_from_slice(b);
                true
            }
            None => false,
        }
    }
}

/// One import slot: the 8 bytes at `rva` hold the address of `name` once bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub dll: String,
    pub name: String,
    pub rva: u32,
}

const DESCRIPTOR: u32 = 20;
/// No image has this many descriptors or imports from one DLL: a bound on the walks.
const MAX_DESCRIPTORS: u32 = 4096;
const MAX_THUNKS: u32 = 65_536;

struct Descriptor {
    lookup: u32,
    name: String,
    slots: u32,
}

/// The descriptor at `rva`, if it looks like one: names a `.dll` and has an 8-byte aligned slot table inside.
fn descriptor(img: &(impl Image + ?Sized), rva: u32) -> Option<Descriptor> {
    let lookup = img.u32(rva)?;
    let name_rva = img.u32(rva + 12)?;
    let slots = img.u32(rva + 16)?;
    let size = img.size();
    if name_rva == 0 || name_rva >= size || slots == 0 || slots >= size || slots % 8 != 0 || lookup >= size {
        return None;
    }
    let name = img.name(name_rva, 256)?;
    name.to_ascii_lowercase()
        .ends_with(".dll")
        .then_some(Descriptor { lookup, name, slots })
}

fn is_terminator(img: &(impl Image + ?Sized), rva: u32) -> bool {
    let mut b = [0u8; DESCRIPTOR as usize];
    img.read(rva, &mut b) && b.iter().all(|&x| x == 0)
}

/// The RVA of the first import descriptor, from the import directory entry.
fn first_descriptor(img: &(impl Image + ?Sized)) -> Result<Option<u32>, String> {
    let pe = img.u32(0x3c).ok_or("no DOS header")?;
    if img.u32(pe) != Some(0x0000_4550) {
        return Err("no PE signature".into());
    }
    let opt = pe + 24;
    if img.u16(opt) != Some(0x20b) {
        return Err("not a PE32+ image".into());
    }
    let dirs = img.u32(opt + 108).ok_or("no data directories")?;
    if dirs < 2 {
        return Ok(None);
    }
    let at = img.u32(opt + 112 + 8).ok_or("no import directory")?;
    if at == 0 {
        return Ok(None);
    }
    // A prepared image: the directory is the terminator, the descriptors are before it.
    let mut first = at;
    if is_terminator(img, at) {
        let mut n = 0;
        while n < MAX_DESCRIPTORS && first >= DESCRIPTOR && descriptor(img, first - DESCRIPTOR).is_some() {
            first -= DESCRIPTOR;
            n += 1;
        }
    }
    Ok(Some(first))
}

/// The slots of the functions `wanted` that the image imports from a DLL whose name contains `dll` (any case).
pub fn import_slots(img: &(impl Image + ?Sized), dll: &str, wanted: &[&str]) -> Result<Vec<Slot>, String> {
    let dll = dll.to_ascii_lowercase();
    let Some(first) = first_descriptor(img)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut at = first;
    for _ in 0..MAX_DESCRIPTORS {
        let Some(d) = descriptor(img, at) else { break };
        at += DESCRIPTOR;
        if !d.name.to_ascii_lowercase().contains(&dll) {
            continue;
        }
        // The names: from the lookup table, or (none) from the slots themselves while not bound yet.
        let table = if d.lookup != 0 { d.lookup } else { d.slots };
        for i in 0..MAX_THUNKS {
            let Some(entry) = img.u64(table + 8 * i) else { break };
            if entry == 0 {
                break;
            }
            if entry >> 63 != 0 || entry >= u64::from(img.size()) {
                continue; // by ordinal, or a bound address in a slot table read for names
            }
            if let Some(name) = img.name(entry as u32 + 2, 256)
                && wanted.contains(&name.as_str())
            {
                out.push(Slot {
                    dll: d.name.clone(),
                    name,
                    rva: d.slots + 8 * i,
                });
            }
        }
    }
    Ok(out)
}

/// Whether a slot value is a bound address rather than the RVA of a name the binder has yet to replace.
pub fn is_bound(value: u64, image_size: u32) -> bool {
    value != 0 && value >> 63 == 0 && value >= u64::from(image_size)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small PE32+ image: imports from `kernel32.dll` and `xapu.dll`, with lookup tables (`lookup`) or without;
    /// `prepared` points the import directory at the terminator, as VODKA's prepared copy does.
    pub(crate) fn image(lookup: bool, prepared: bool) -> (Vec<u8>, u32) {
        let mut b = vec![0u8; 0x3000];
        let put32 = |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        let put64 = |b: &mut Vec<u8>, at: usize, v: u64| b[at..at + 8].copy_from_slice(&v.to_le_bytes());
        let put = |b: &mut Vec<u8>, at: usize, s: &[u8]| b[at..at + s.len()].copy_from_slice(s);
        put32(&mut b, 0x3c, 0x80);
        put32(&mut b, 0x80, 0x4550);
        let opt = 0x80 + 24;
        b[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        put32(&mut b, opt + 56, 0x3000);
        put32(&mut b, opt + 108, 16);
        // Names.
        put(&mut b, 0x2000, b"KERNEL32.dll\0");
        put(&mut b, 0x2010, b"xapu.dll\0");
        let names = [
            "\0\0Sleep\0",
            "\0\0XApuConnect\0",
            "\0\0XApuEnqueueCommand\0",
            "\0\0XApuDequeueResult\0",
            "\0\0XApuDisconnect\0",
        ];
        let mut name_rva = Vec::new();
        let mut at = 0x2100;
        for n in names {
            put(&mut b, at, n.as_bytes());
            name_rva.push(at as u64);
            at += 0x20;
        }
        // Lookup tables at 0x2400 (kernel32) / 0x2420 (xapu), slots at 0x1000 / 0x1020.
        put64(&mut b, 0x1000, name_rva[0]);
        if lookup {
            put64(&mut b, 0x2400, name_rva[0]);
        }
        for (i, rva) in name_rva[1..].iter().enumerate() {
            put64(&mut b, 0x1020 + 8 * i, *rva);
            if lookup {
                put64(&mut b, 0x2420 + 8 * i, *rva);
            }
        }
        // Descriptors at 0x2800, terminator after.
        let desc = |b: &mut Vec<u8>, at: usize, lookup: u32, name: u32, slots: u32| {
            put32(b, at, lookup);
            put32(b, at + 12, name);
            put32(b, at + 16, slots);
        };
        desc(&mut b, 0x2800, if lookup { 0x2400 } else { 0 }, 0x2000, 0x1000);
        desc(&mut b, 0x2814, if lookup { 0x2420 } else { 0 }, 0x2010, 0x1020);
        put32(&mut b, opt + 112 + 8, if prepared { 0x2828 } else { 0x2800 });
        (b, 0x1020)
    }

    const WANTED: [&str; 3] = ["XApuConnect", "XApuDequeueResult", "XApuDisconnect"];

    #[test]
    fn finds_the_slots_in_every_layout() {
        for lookup in [true, false] {
            for prepared in [true, false] {
                let (img, slots) = image(lookup, prepared);
                let found = import_slots(img.as_slice(), "xapu", &WANTED).unwrap();
                let got: Vec<_> = found.iter().map(|s| (s.name.as_str(), s.rva)).collect();
                assert_eq!(
                    got,
                    [
                        ("XApuConnect", slots),
                        ("XApuDequeueResult", slots + 16),
                        ("XApuDisconnect", slots + 24)
                    ],
                    "lookup={lookup} prepared={prepared}"
                );
                assert!(found.iter().all(|s| s.dll == "xapu.dll"));
            }
        }
    }

    #[test]
    fn bound_slots_still_found_through_the_lookup_table() {
        let (mut img, slots) = image(true, true);
        for i in 0..4 {
            let at = (slots + 8 * i) as usize;
            img[at..at + 8].copy_from_slice(&(0x1_4000_0000u64 + u64::from(i)).to_le_bytes());
        }
        assert_eq!(import_slots(img.as_slice(), "XAPU", &WANTED).unwrap().len(), 3);
    }

    #[test]
    fn nothing_for_another_dll_or_no_imports() {
        let (img, _) = image(true, true);
        assert!(import_slots(img.as_slice(), "xaudio", &WANTED).unwrap().is_empty());
        let (mut img, _) = image(true, false);
        img[0x80 + 24 + 112 + 8..][..4].copy_from_slice(&0u32.to_le_bytes());
        assert!(import_slots(img.as_slice(), "xapu", &WANTED).unwrap().is_empty());
        assert!(import_slots(&[0u8; 64][..], "xapu", &WANTED).is_err());
    }

    #[test]
    fn bound_or_not() {
        assert!(!is_bound(0x2120, 0x3000));
        assert!(!is_bound(0, 0x3000));
        assert!(!is_bound(1 << 63 | 5, 0x3000));
        assert!(is_bound(0x1_4012_3456, 0x3000));
    }
}
