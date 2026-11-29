//! FontForge's image writers for exported glyph bitmaps, ported from
//! gutils: `GImageWriteXbm` (gimagewritexbm.c), `GImageWriteBmp`
//! (gimagewritebmp.c) and `GImageWritePng` (gimagewritepng.cpp, which
//! drives libpng). The PNG writer reproduces what libpng 1.6 writes for
//! FontForge's palette images: IHDR, PLTE, IDAT chunks of at most 8192
//! bytes deflated by zlib at its default level with no row filters and the
//! window libpng shrinks to the image size, its CMF byte optimised, IEND.

/// A `struct _GImage`: a 1-bit image (`it_mono`, bits most significant
/// first) or an indexed one with a clut (`it_index`, a byte a pixel).
#[derive(Clone, Debug)]
pub struct GImage {
    pub width: usize,
    pub height: usize,
    pub bytes_per_line: usize,
    pub data: Vec<u8>,
    /// `None` for `it_mono`; RGB colours otherwise.
    pub clut: Option<Vec<u32>>,
}

impl GImage {
    fn row(&self, i: usize) -> &[u8] {
        let s = (i * self.bytes_per_line).min(self.data.len());
        &self.data[s..(s + self.bytes_per_line).min(self.data.len())]
    }
}

/// `GImageWriteXbm`: `None` when the image is not 1-bit (the C returns
/// -1 before opening the file).
pub fn xbm(img: &GImage, filename: &str) -> Option<String> {
    if img.clut.is_some() {
        eprintln!("Image must be mono color.");
        return None;
    }
    let base = filename.rsplit('/').next().unwrap_or(filename);
    let mut stem: String = base.chars().take(255).collect();
    if let Some(p) = stem.rfind('.').filter(|&p| p != 0) {
        stem.truncate(p);
    }
    let mut out = format!("#define {stem}_width {}\n#define {stem}_height {}\nstatic unsigned char {stem}_bits[] = {{\n", img.width, img.height);
    (0..img.height).for_each(|i| {
        out.push_str("  ");
        let row = img.row(i);
        (0..img.bytes_per_line).for_each(|j| {
            let val = row.get(j).copied().unwrap_or(0);
            let rev = val.reverse_bits();
            let last = i == img.height - 1 && j == img.bytes_per_line - 1;
            out.push_str(&format!("0x{:02x}{}", rev ^ 0xff, if last { "" } else { ", " }));
        });
        out.push('\n');
    });
    out.push_str("};\n");
    Some(out)
}

/// `GImageWrite_Bmp`. Header fields go through the C's `putl(short)`, so
/// values above 32767 wrap as it writes them.
pub fn bmp(img: &GImage) -> Vec<u8> {
    let putl = |o: &mut Vec<u8>, v: i64| o.extend(((v as i16) as i32).to_le_bytes());
    let puts = |o: &mut Vec<u8>, v: i64| o.extend((v as i16).to_le_bytes());
    let (ncol, bits) = match &img.clut {
        None => (2usize, 1),
        Some(c) => (c.len(), if c.len() <= 16 { 4 } else { 8 }),
    };
    let clutsize = ncol * 4;
    let imagesize = ((img.bytes_per_line + 3) & !3) * img.height;
    let offset = 14 + 40 + clutsize;
    let filesize = offset + imagesize;
    let mut o = vec![b'B', b'M'];
    putl(&mut o, filesize as i64);
    puts(&mut o, 0);
    puts(&mut o, 0);
    putl(&mut o, offset as i64);
    putl(&mut o, 40);
    putl(&mut o, img.width as i64);
    putl(&mut o, img.height as i64);
    puts(&mut o, 1);
    puts(&mut o, bits);
    putl(&mut o, 0);
    putl(&mut o, imagesize as i64);
    putl(&mut o, 3000);
    putl(&mut o, 3000);
    putl(&mut o, ncol as i64);
    putl(&mut o, 0);
    match &img.clut {
        Some(c) => c.iter().for_each(|col| o.extend([(col & 0xff) as u8, ((col >> 8) & 0xff) as u8, ((col >> 16) & 0xff) as u8, 0])),
        None => o.extend([0, 0, 0, 0, 0xff, 0xff, 0xff, 0]),
    }
    let byte = |r: &[u8], k: usize| r.get(k).copied().unwrap_or(0);
    (0..img.height).rev().for_each(|row| {
        let r = img.row(row);
        let pad = match bits {
            8 => {
                (0..img.width).for_each(|k| o.push(byte(r, k)));
                4 - (img.width & 3)
            }
            4 => {
                (0..img.width / 2).for_each(|k| o.push((byte(r, 2 * k) << 4) | byte(r, 2 * k + 1)));
                if img.width & 1 != 0 {
                    o.push(byte(r, img.width - 1) << 4);
                }
                4 - (((img.width + 1) >> 1) & 3)
            }
            _ => {
                (0..img.bytes_per_line).for_each(|k| o.push(byte(r, k)));
                4 - (img.bytes_per_line & 3)
            }
        };
        if pad & 1 != 0 {
            o.push(0);
        }
        if pad & 2 != 0 {
            o.extend([0, 0]);
        }
    });
    o
}

fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let mut c = tag.to_vec();
    c.extend(data);
    out.extend(&c);
    out.extend(crc32(&c).to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    (0..256u32).for_each(|n| {
        let mut c = n;
        (0..8).for_each(|_| c = if c & 1 != 0 { 0xedb88320 ^ (c >> 1) } else { c >> 1 });
        table[n as usize] = c;
    });
    !data.iter().fold(0xffff_ffffu32, |c, &b| table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8))
}

/// `GImageWritePng`, non-interlaced.
pub fn png(img: &GImage) -> Vec<u8> {
    let num_palette = img.clut.as_ref().map_or(2, Vec::len);
    let bit_depth: usize = if num_palette <= 2 {
        1
    } else if num_palette <= 4 {
        2
    } else if num_palette <= 16 {
        4
    } else {
        8
    };
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend((img.width as u32).to_be_bytes());
    ihdr.extend((img.height as u32).to_be_bytes());
    ihdr.extend([bit_depth as u8, 3, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    let plte: Vec<u8> = match &img.clut {
        None => vec![0, 0, 0, 0xff, 0xff, 0xff],
        Some(c) => c.iter().flat_map(|col| [((col >> 16) & 0xff) as u8, ((col >> 8) & 0xff) as u8, (col & 0xff) as u8]).collect(),
    };
    chunk(&mut out, b"PLTE", &plte);
    // Rows as libpng receives them: a byte_data image of fewer than 8 bits
    // is packed first (PackByteDataForPNG); a filter byte of 0 leads each.
    let rowbytes = (img.width * bit_depth).div_ceil(8);
    let unpacked = bit_depth < 8 && img.bytes_per_line > rowbytes;
    let mut raw = Vec::with_capacity(img.height * (rowbytes + 1));
    (0..img.height).for_each(|i| {
        raw.push(0);
        let r = img.row(i);
        if unpacked {
            let per = 8 / bit_depth;
            let mask = (1u8 << bit_depth) - 1;
            let mut packed = vec![0u8; rowbytes];
            (0..img.width).for_each(|x| {
                let s = r.get(x).copied().unwrap_or(0) & mask;
                packed[x / per] |= s << (8 - (x % per + 1) * bit_depth);
            });
            raw.extend(packed);
        } else {
            (0..rowbytes).for_each(|k| raw.push(r.get(k).copied().unwrap_or(0)));
        }
    });
    // png_deflate_claim shrinks the window to the image; zlib has no 8.
    let data_size = raw.len();
    let mut window_bits = 15u8;
    if data_size <= 16384 {
        let mut half = 1usize << (window_bits - 1);
        while data_size + 262 <= half {
            half >>= 1;
            window_bits -= 1;
        }
    }
    let window_bits = window_bits.max(9);
    let mut z = flate2::Compress::new_with_window_bits(flate2::Compression::new(6), true, window_bits);
    let mut zdata = Vec::with_capacity(data_size + 64);
    loop {
        let before = z.total_in() as usize;
        let status = z.compress_vec(&raw[before..], &mut zdata, flate2::FlushCompress::Finish).unwrap_or(flate2::Status::StreamEnd);
        if status == flate2::Status::StreamEnd {
            break;
        }
        zdata.reserve(4096);
    }
    // optimize_cmf.
    if data_size <= 16384 && zdata.len() >= 2 {
        let cmf = zdata[0] as usize;
        if cmf & 0x0f == 8 && cmf & 0xf0 <= 0x70 {
            let mut cinfo = cmf >> 4;
            let mut half = 1usize << (cinfo + 7);
            if data_size <= half {
                loop {
                    half >>= 1;
                    cinfo -= 1;
                    if !(cinfo > 0 && data_size <= half) {
                        break;
                    }
                }
                let cmf = (cmf & 0x0f) | (cinfo << 4);
                zdata[0] = cmf as u8;
                let mut tmp = (zdata[1] & 0xe0) as usize;
                tmp += 0x1f - ((cmf << 8) + tmp) % 0x1f;
                zdata[1] = tmp as u8;
            }
        }
    }
    zdata.chunks(8192).for_each(|c| chunk(&mut out, b"IDAT", c));
    chunk(&mut out, b"IEND", &[]);
    out
}
