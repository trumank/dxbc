use pretty_hex::PrettyHex;
use rspirv::binary::Disassemble;

fn main() {
    let spirv = include_bytes!("shader.spirv");

    let module = dxbcross::SpirvModule::from_bytes(spirv);
    let dxbc = module.translate_entrypoint("vs", dxbcross::TargetVersion::V5_0);

    let mut loader = rspirv::dr::Loader::new();
    rspirv::binary::parse_bytes(&spirv[..], &mut loader).unwrap();
    let module = loader.module();

    println!("{}", module.disassemble());
    //println!("{:#?}", module);
    let bytes: Vec<u8> = dxbc.iter().flat_map(|&w| w.to_le_bytes()).collect();
    println!("{:?}", bytes.hex_dump());

    use std::fs::File;
    use std::io::Write;
    File::create("../dxbcd/assembled.dxbc")
        .unwrap()
        .write_all(&bytes)
        .unwrap();
}
