use crate::md5;
use byteorder::{ByteOrder, LittleEndian};

fn bytes_to_u32_array(bytes: &[u8; 64]) -> [u32; 16] {
    let mut result = [0u32; 16];
    for i in 0..16 {
        result[i] = LittleEndian::read_u32(&bytes[i * 4..]);
    }
    result
}

pub fn checksum(module: &[u8]) -> [u32; 4] {
    let mut cxt = md5::Context::new();

    let module = &module[0x14..];
    let bits = (module.len() * 8) as u32;
    let full_chunk_sz = module.len() as u32 & 0xffffffc0;
    cxt.consume(&module[..full_chunk_sz as usize]);

    let mut last_chunk_sz = module.len() as u32 - full_chunk_sz;
    let mut padding_sz = 64 - last_chunk_sz;
    let last_data = &module[full_chunk_sz as usize..];

    if last_chunk_sz >= 56 {
        cxt.consume(&last_data[..last_chunk_sz as usize]);
        cxt.consume(&md5::PADDING[..padding_sz as usize]);

        let mut input = bytes_to_u32_array(&cxt.input);

        input[0] = bits;
        input[15] = (bits >> 2) | 1;

        md5::transform(&mut cxt.buffer, &input);
    } else {
        cxt.consume(&bits.to_le_bytes());

        if last_chunk_sz != 0 {
            cxt.consume(&last_data[..last_chunk_sz as usize]);
        }

        last_chunk_sz += 4;
        padding_sz -= 4;

        let start = last_chunk_sz as usize;
        let len = start + padding_sz as usize;

        cxt.input[start..len].copy_from_slice(&md5::PADDING[..padding_sz as usize]);

        let mut input = bytes_to_u32_array(&cxt.input);

        input[15] = (bits >> 2) | 1;

        md5::transform(&mut cxt.buffer, &input);
    }

    cxt.buffer
}
