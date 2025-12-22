extern crate dxbc;
extern crate term;

use dxbc::binary::*;
use dxbc::dr::shex::*;
use dxbc::dr::*;

use byteorder::{ByteOrder, LittleEndian};
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Write};

enum Output {
    Terminal(Box<term::StdoutTerminal>),
    Plain(io::Stdout),
}

impl Output {
    fn new() -> Self {
        let stdout = io::stdout();
        if stdout.is_terminal() {
            if let Some(term) = term::stdout() {
                return Output::Terminal(term);
            }
        }
        Output::Plain(stdout)
    }

    fn fg(&mut self, color: term::color::Color) -> io::Result<()> {
        if let Output::Terminal(ref mut term) = self {
            term.fg(color)
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        }
        Ok(())
    }

    fn reset(&mut self) -> io::Result<()> {
        if let Output::Terminal(ref mut term) = self {
            term.reset()
                .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        }
        Ok(())
    }
}

impl Write for Output {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Output::Terminal(term) => term.write(buf),
            Output::Plain(stdout) => stdout.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Output::Terminal(term) => term.flush(),
            Output::Plain(stdout) => stdout.flush(),
        }
    }
}

struct DisasmConsumer {
    out: Output,
    indent: u32,
    base_offset: u32,
}

const COMMENT_COLOR: term::color::Color = term::color::BRIGHT_BLACK;
const OPCODE_COLOR: term::color::Color = term::color::BLUE;
const IMMEDIATE_COLOR: term::color::Color = term::color::BRIGHT_BLACK;

#[derive(Clone, Copy, PartialEq)]
enum ImmediateFormat {
    Float,        // 1.500000 - always uses spaces
    FloatCompact, // 1.500000 - no spaces for integer-looking values (for mov/movc)
    SignedInt,    // -5, 10
    UnsignedInt,  // 5, 10
    Hex,          // 0xDEADBEEF
}

fn get_name_token_name(mode: NameToken) -> &'static str {
    match mode {
        NameToken::Undefined => "undefined",
        NameToken::Position => "position",
        NameToken::ClipDistance => "clip_distance",
        NameToken::CullDistance => "cull_distance",
        NameToken::RenderTargetArrayIndex => "rendertarget_array_index",
        NameToken::ViewportArrayIndex => "viewport_array_index",
        NameToken::VertexId => "vertex_id",
        NameToken::PrimitiveId => "primitive_id",
        NameToken::InstanceId => "instance_id",
        NameToken::IsFrontFace => "is_front_face",
        NameToken::SampleIndex => "sampleIndex",
        _ => "TODO",
    }
}

fn get_interpolation_mode_name(mode: InterpolationMode) -> &'static str {
    match mode {
        InterpolationMode::Undefined => "undefined",
        InterpolationMode::Constant => "constant",
        InterpolationMode::Linear => "linear",
        InterpolationMode::LinearCentroid => "linear centroid",
        InterpolationMode::LinearNoPerspective => "linear noperspective",
        InterpolationMode::LinearNoPerspectiveCentroid => "linear noperspective centroid",
        InterpolationMode::LinearSample => "linear sample",
        InterpolationMode::LinearNoPerspectiveSample => "linear noperspective sample",
    }
}

fn get_test_boolean_name(test: TestBoolean) -> &'static str {
    match test {
        TestBoolean::Zero => "z",
        TestBoolean::NonZero => "nz",
    }
}

fn get_cb_access_pattern_name(pattern: ConstantBufferIndexPattern) -> &'static str {
    match pattern {
        ConstantBufferIndexPattern::Immediate => "immediateIndexed",
        ConstantBufferIndexPattern::Dynamic => "dynamicIndexed",
    }
}

fn get_sampler_mode_name(mode: SamplerMode) -> &'static str {
    match mode {
        SamplerMode::Default => "mode_default",
        SamplerMode::Comparison => "mode_comparison",
        SamplerMode::Mono => "mode_mono",
    }
}

fn get_resource_return_type_name(ty: dxbc::dr::shex::ResourceReturnType) -> &'static str {
    use dxbc::dr::shex::ResourceReturnType;
    match ty {
        ResourceReturnType::Unorm => "unorm",
        ResourceReturnType::Snorm => "snorm",
        ResourceReturnType::Sint => "sint",
        ResourceReturnType::Uint => "uint",
        ResourceReturnType::Float => "float",
        ResourceReturnType::Mixed => "mixed",
        ResourceReturnType::Double => "double",
        ResourceReturnType::Continued => "continued",
        ResourceReturnType::Unused => "unused",
    }
}

fn get_resource_dimension_name(dim: ResourceDimension) -> &'static str {
    match dim {
        ResourceDimension::Unknown => "unknown",
        ResourceDimension::Buffer => "buffer",
        ResourceDimension::Texture1D => "texture1d",
        ResourceDimension::Texture2D => "texture2d",
        ResourceDimension::Texture2DMS => "texture2dms",
        ResourceDimension::Texture3D => "texture3d",
        ResourceDimension::TextureCube => "texturecube",
        ResourceDimension::Texture1DArray => "texture1darray",
        ResourceDimension::Texture2DArray => "texture2darray",
        ResourceDimension::Texture2DMSArray => "texture2dmsarray",
        ResourceDimension::TextureCubeArray => "texturecubearray",
        ResourceDimension::RawBuffer => "raw_buffer",
        ResourceDimension::StructuredBuffer => "structured_buffer",
    }
}

fn format_float_literal(val: u32) -> String {
    let exponent = (val >> 23) & 0xFF;
    let mantissa = val & 0x7FFFFF;
    let sign = val >> 31;

    // Denormalized floats (exponent == 0, mantissa != 0) - show as integer
    if exponent == 0 && mantissa != 0 {
        return format!("{}", val);
    }

    // Infinity (exponent == 0xFF, mantissa == 0) - show as hex
    // NaN (exponent == 0xFF, mantissa != 0) - show as unsigned decimal
    if exponent == 0xFF {
        if mantissa == 0 {
            return format!("0x{:x}", val);
        } else {
            return format!("{}", val);
        }
    }

    let f = f32::from_bits(val);

    // Negative zero
    if val == 0x80000000 {
        return "-0".to_string();
    }

    // Check if the float is exactly representable as an integer
    if f.is_finite() && f == f.trunc() && f.abs() < 1e9 {
        format!("{}", f as i64)
    } else {
        // d3dcompiler shows f32 with f64-level precision
        format!("{}", f as f64)
    }
}

fn format_double_literal(val: u64) -> String {
    let f = f64::from_bits(val);
    // Check if the double is exactly representable as an integer
    if f.is_finite() && f == f.trunc() && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        format!("{}", f)
    }
}

impl DisasmConsumer {
    fn new() -> Self {
        Self {
            out: Output::new(),
            indent: 0,
            base_offset: 0,
        }
    }

    fn begin_instruction<'a>(&mut self, opcode: OpcodeToken0<'a>, offset: u32, instruction: &str) {
        self.out.fg(COMMENT_COLOR).unwrap();
        write!(self.out, "{:#x}: ", self.base_offset + offset).unwrap();
        self.out.reset().unwrap();

        if self.indent > 0 {
            write!(self.out, "{}", "  ".repeat(self.indent as usize)).unwrap();
        }

        self.out.fg(OPCODE_COLOR).unwrap();
        write!(self.out, "{}", instruction).unwrap();
    }

    fn end_instruction(&mut self) {
        self.out.reset().unwrap();

        write!(self.out, " ").unwrap();
    }

    fn write_instruction<'a>(&mut self, opcode: OpcodeToken0<'a>, offset: u32, instruction: &str) {
        self.begin_instruction(opcode, offset, instruction);

        let mut ex = opcode.get_extended_opcode();
        while let Some(opcode) = ex {
            // TODO:
            ex = opcode.get_extended_opcode();
        }

        self.end_instruction();
    }

    fn write_instruction_sat<'a>(
        &mut self,
        opcode: OpcodeToken0<'a>,
        offset: u32,
        instruction: &str,
    ) {
        self.begin_instruction(opcode, offset, instruction);
        if opcode.is_saturated() {
            write!(self.out, "_sat").unwrap();
        }

        let mut ex = opcode.get_extended_opcode();
        while let Some(opcode) = ex {
            // TODO:
            ex = opcode.get_extended_opcode();
        }

        self.end_instruction();
    }

    fn write_resource_return_type<'a>(
        &mut self,
        _opcode: OpcodeToken0<'a>,
        return_type: ResourceReturnTypeToken0<'a>,
    ) {
        write!(
            self.out,
            "({},{},{},{})",
            get_resource_return_type_name(return_type.get_return_type(ComponentName::X)),
            get_resource_return_type_name(return_type.get_return_type(ComponentName::Y)),
            get_resource_return_type_name(return_type.get_return_type(ComponentName::Z)),
            get_resource_return_type_name(return_type.get_return_type(ComponentName::W)),
        )
        .unwrap();
    }

    fn write_indexable_suffix<'a>(&mut self, opcode: OpcodeToken0<'a>) {
        // Walk through extended opcodes to find ResourceDim and ResourceReturnType
        let mut dim = None;
        let mut return_type = None;
        let mut stride = None;

        let mut ex = opcode.get_extended_opcode();
        while let Some(ext) = ex {
            match ext.get_extended_opcode_type() {
                ExtendedOpcodeType::ResourceDim => {
                    dim = Some(ext.get_extended_resource_dimension());
                    stride = Some(ext.get_extended_resource_structure_stride());
                }
                ExtendedOpcodeType::ResourceReturnType => {
                    return_type = Some((
                        ext.get_extended_resource_return_type(ComponentName::X),
                        ext.get_extended_resource_return_type(ComponentName::Y),
                        ext.get_extended_resource_return_type(ComponentName::Z),
                        ext.get_extended_resource_return_type(ComponentName::W),
                    ));
                }
                _ => {}
            }
            ex = ext.get_extended_opcode();
        }

        if let Some(d) = dim {
            // For structured buffers, show both stride and return type
            if matches!(d, ResourceDimension::StructuredBuffer) {
                if let Some(s) = stride {
                    write!(self.out, "_indexable(structured_buffer, stride={})", s).unwrap();
                } else {
                    write!(self.out, "_indexable(structured_buffer)").unwrap();
                }
                // Structured buffers also include return type after stride
                if let Some((x, y, z, w)) = return_type {
                    write!(
                        self.out,
                        "({},{},{},{})",
                        get_resource_return_type_name(x),
                        get_resource_return_type_name(y),
                        get_resource_return_type_name(z),
                        get_resource_return_type_name(w),
                    )
                    .unwrap();
                }
            } else {
                write!(self.out, "_indexable({})", get_resource_dimension_name(d)).unwrap();
                if let Some((x, y, z, w)) = return_type {
                    write!(
                        self.out,
                        "({},{},{},{})",
                        get_resource_return_type_name(x),
                        get_resource_return_type_name(y),
                        get_resource_return_type_name(z),
                        get_resource_return_type_name(w),
                    )
                    .unwrap();
                }
            }
        }
    }

    fn write_mask(&mut self, mask: ComponentMask) {
        if mask.contains(ComponentMask::COMPONENT_MASK_R) {
            write!(self.out, "x").unwrap();
        }
        if mask.contains(ComponentMask::COMPONENT_MASK_G) {
            write!(self.out, "y").unwrap();
        }
        if mask.contains(ComponentMask::COMPONENT_MASK_B) {
            write!(self.out, "z").unwrap();
        }
        if mask.contains(ComponentMask::COMPONENT_MASK_A) {
            write!(self.out, "w").unwrap();
        }
    }

    fn write_immediate<'a>(&mut self, imm: Immediate<'a>) {
        match imm {
            Immediate::U32(val) => {
                write!(self.out, "{}", val).unwrap();
            }
            Immediate::U64(val) => {
                write!(self.out, "{}", val).unwrap();
            }
            Immediate::Relative(operand) => {
                self.write_operand(&operand, ImmediateFormat::Float);
                write!(self.out, " + 0").unwrap();
            }
            Immediate::U32Relative(val, operand) => {
                self.write_operand(&operand, ImmediateFormat::Float);
                write!(self.out, " + {}", val).unwrap();
            }
            Immediate::U64Relative(val, operand) => {
                self.write_operand(&operand, ImmediateFormat::Float);
                write!(self.out, " + {}", val).unwrap();
            }
        }
    }

    fn write_operands<'a>(&mut self, operands: &[OperandToken0<'a>], format: ImmediateFormat) {
        let len = operands.len();

        for (idx, operand) in operands.iter().enumerate() {
            self.write_operand(operand, format);
            if idx + 1 != len {
                write!(self.out, ", ").unwrap();
            }
        }

        writeln!(self.out).unwrap();
    }

    fn write_operand<'a>(&mut self, operand: &OperandToken0<'a>, format: ImmediateFormat) {
        let ty = operand.get_operand_type();

        match ty {
            OperandType::Immediate32 | OperandType::Immediate64 => {
                if let OperandType::Immediate32 = ty {
                    write!(self.out, "l(").unwrap();
                } else {
                    write!(self.out, "d(").unwrap();
                }

                self.out.fg(IMMEDIATE_COLOR).unwrap();
                let mut literals = Vec::new();
                let immediates = operand.get_immediates();
                for imm in immediates {
                    match imm {
                        Immediate::U32(val) => {
                            let formatted = match format {
                                ImmediateFormat::Float | ImmediateFormat::FloatCompact => {
                                    format_float_literal(val)
                                }
                                ImmediateFormat::SignedInt => format!("{}", val as i32),
                                ImmediateFormat::UnsignedInt => format!("{}", val),
                                ImmediateFormat::Hex => {
                                    // Show decimal for small values and values near max (like -1, -2, ... -256)
                                    if val < 0x4000 || val >= 0xffffff00 {
                                        format!("{}", val)
                                    } else {
                                        format!("0x{:x}", val)
                                    }
                                }
                            };
                            literals.push(formatted);
                        }
                        Immediate::U64(val) => {
                            let formatted = match format {
                                ImmediateFormat::Float | ImmediateFormat::FloatCompact => {
                                    format_double_literal(val)
                                }
                                ImmediateFormat::SignedInt => format!("{}", val as i64),
                                ImmediateFormat::UnsignedInt => format!("{}", val),
                                ImmediateFormat::Hex => {
                                    if val < 0x4000 || val >= 0xffffffffffffff00 {
                                        format!("{}", val)
                                    } else {
                                        format!("0x{:x}", val)
                                    }
                                }
                            };
                            literals.push(formatted);
                        }
                        _ => {}
                    }
                }
                // d3dcompiler spacing rule:
                // - FloatCompact: never use spaces (for mov/movc)
                // - Everything else: always use spaces
                let separator = match format {
                    ImmediateFormat::FloatCompact => ",",
                    _ => ", ",
                };
                write!(self.out, "{}", literals.join(separator)).unwrap();
                self.out.reset().unwrap();

                write!(self.out, ")").unwrap();
            }
            _ => {}
        }

        if let Some(operand) = operand.get_extended_operand() {
            match operand.get_operand_modifier() {
                OperandModifier::None => {}
                OperandModifier::Neg => {
                    write!(self.out, "-").unwrap();
                }
                OperandModifier::Abs => {
                    write!(self.out, "|").unwrap();
                }
                OperandModifier::AbsNeg => {
                    write!(self.out, "-|").unwrap();
                }
            }
        }

        let prefix = match ty {
            OperandType::Temp => "r",
            OperandType::Input => "v",
            OperandType::Output => "o",
            OperandType::Resource => "t",
            OperandType::Sampler => "s",
            OperandType::ConstantBuffer => "cb",
            OperandType::UnorderedAccessView => "u",
            OperandType::ThreadGroupSharedMemory => "g",
            OperandType::InputThreadId => "vThreadID",
            OperandType::InputThreadGroupId => "vThreadGroupID",
            OperandType::InputThreadIdInGroup => "vThreadIDInGroup",
            OperandType::InputThreadIdInGroupFlattened => "vThreadIDInGroupFlattened",
            OperandType::InputCoverageMask => "vCoverage",
            OperandType::ImmediateConstantBuffer => "icb",
            OperandType::IndexableTemp => "x",
            OperandType::OutputDepth => {
                write!(self.out, "oDepth").unwrap();
                return;
            }
            OperandType::OutputDepthGreaterEqual => {
                write!(self.out, "oDepthGE").unwrap();
                return;
            }
            OperandType::OutputDepthLessEqual => {
                write!(self.out, "oDepthLE").unwrap();
                return;
            }
            OperandType::OutputCoverageMask => {
                write!(self.out, "oMask").unwrap();
                return;
            }
            OperandType::Null => {
                write!(self.out, "null").unwrap();
                return;
            }
            OperandType::Immediate32 | OperandType::Immediate64 => {
                return;
            }
            _ => "",
        };

        write!(self.out, "{}", prefix).unwrap();

        let dim = operand.get_index_dimension();

        // Indexed inputs (like in geometry/hull shaders) use v[idx0][idx1] format
        let use_bracket_format = matches!(ty, OperandType::Input | OperandType::Output)
            && matches!(dim, IndexDimension::D2);

        // ImmediateConstantBuffer always uses brackets: icb[index]
        let use_single_bracket = matches!(ty, OperandType::ImmediateConstantBuffer);

        match dim {
            IndexDimension::D1 => {
                if use_single_bracket {
                    write!(self.out, "[").unwrap();
                    self.write_immediate(operand.get_immediate(0));
                    write!(self.out, "]").unwrap();
                } else {
                    self.write_immediate(operand.get_immediate(0));
                }
            }
            IndexDimension::D2 => {
                if use_bracket_format {
                    write!(self.out, "[").unwrap();
                    self.write_immediate(operand.get_immediate(0));
                    write!(self.out, "][").unwrap();
                    self.write_immediate(operand.get_immediate(1));
                    write!(self.out, "]").unwrap();
                } else {
                    self.write_immediate(operand.get_immediate(0));
                    write!(self.out, "[").unwrap();
                    self.write_immediate(operand.get_immediate(1));
                    write!(self.out, "]").unwrap();
                }
            }
            _ => {}
        }
        /*match immediate {
            Immediate::U32(vals) => {
                match vals.len() {
                    1 => {
                        write!(self.out, "{}", vals[0]).unwrap();
                    },
                    2 => {
                        write!(self.out, "{}[{}]", vals[0], vals[1]).unwrap();
                    },
                    _ => {}
                }
            },
            _ => {}
        }*/

        fn write_swizzle_component(disasm: &mut DisasmConsumer, val: ComponentName) {
            match val {
                ComponentName::X => {
                    disasm.out.fg(term::color::RED).unwrap();
                    write!(disasm.out, "x").unwrap();
                    disasm.out.reset().unwrap();
                }
                ComponentName::Y => {
                    disasm.out.fg(term::color::GREEN).unwrap();
                    write!(disasm.out, "y").unwrap();
                    disasm.out.reset().unwrap();
                }
                ComponentName::Z => {
                    disasm.out.fg(term::color::CYAN).unwrap();
                    write!(disasm.out, "z").unwrap();
                    disasm.out.reset().unwrap();
                }
                ComponentName::W => {
                    disasm.out.fg(term::color::WHITE).unwrap();
                    write!(disasm.out, "w").unwrap();
                    disasm.out.reset().unwrap();
                }
            }
        }

        match operand.get_component_select_mode() {
            ComponentSelectMode::Mask => {
                let mask = operand.get_component_mask();

                if !mask.is_empty() {
                    write!(self.out, ".").unwrap();
                }

                self.out.fg(term::color::RED).unwrap();
                if mask.contains(ComponentMask::COMPONENT_MASK_R) {
                    write!(self.out, "x").unwrap();
                }
                self.out.fg(term::color::GREEN).unwrap();
                if mask.contains(ComponentMask::COMPONENT_MASK_G) {
                    write!(self.out, "y").unwrap();
                }
                self.out.fg(term::color::CYAN).unwrap();
                if mask.contains(ComponentMask::COMPONENT_MASK_B) {
                    write!(self.out, "z").unwrap();
                }
                self.out.fg(term::color::WHITE).unwrap();
                if mask.contains(ComponentMask::COMPONENT_MASK_A) {
                    write!(self.out, "w").unwrap();
                }
                self.out.reset().unwrap();
            }
            ComponentSelectMode::Swizzle => {
                write!(self.out, ".").unwrap();

                let swizzle = operand.get_component_swizzle();

                write_swizzle_component(self, swizzle.0);
                write_swizzle_component(self, swizzle.1);
                write_swizzle_component(self, swizzle.2);
                write_swizzle_component(self, swizzle.3);
            }
            ComponentSelectMode::Select1 => {
                write!(self.out, ".").unwrap();

                let swizzle = operand.get_component_swizzle();
                write_swizzle_component(self, swizzle.0);
            }
        }

        if let Some(operand) = operand.get_extended_operand() {
            match operand.get_operand_modifier() {
                OperandModifier::None => {}
                OperandModifier::Neg => {}
                OperandModifier::Abs | OperandModifier::AbsNeg => {
                    write!(self.out, "|").unwrap();
                }
            }
        }
    }
}

impl Consumer for DisasmConsumer {
    fn initialize(&mut self) -> Action {
        self.out.fg(term::color::WHITE).unwrap();

        Action::Continue
    }

    fn finalize(&mut self) -> Action {
        self.out.reset().unwrap();

        Action::Continue
    }

    fn consume_header(&mut self, header: &dxbc::dr::DxbcHeader) -> Action {
        Action::Continue
    }

    fn consume_rdef(&mut self, rdef: &dxbc::dr::RdefChunk) -> Action {
        self.out.fg(COMMENT_COLOR).unwrap();
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "// Generated by {}", rdef.author).unwrap();
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "// Buffer Definitions:").unwrap();

        writeln!(self.out, "//").unwrap();
        for cb in &rdef.constant_buffers {
            writeln!(self.out, "// cbuffer {}", cb.name).unwrap();
            writeln!(self.out, "// {{").unwrap();
            writeln!(self.out, "// }}").unwrap();
        }
        writeln!(self.out, "//").unwrap();

        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "// Resource Bindings:").unwrap();
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "// Name                                 Type  Format         Dim      HLSL Bind  Count").unwrap();
        writeln!(self.out, "// ------------------------------ ---------- ------- ----------- -------------- ------").unwrap();

        for bind in &rdef.resource_bindings {
            // writeln!(self.out, "// {:30} {:10}", bind.name, return_type, bind.).unwrap();
        }
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "//").unwrap();

        self.out.reset().unwrap();

        Action::Continue
    }

    fn consume_isgn(&mut self, isgn: &dxbc::dr::IOsgnChunk) -> Action {
        self.out.fg(COMMENT_COLOR).unwrap();

        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "// Input signature:").unwrap();
        writeln!(self.out, "//").unwrap();
        writeln!(
            self.out,
            "// Name                 Index   Mask Register SysValue  Format   Used"
        )
        .unwrap();
        writeln!(
            self.out,
            "// -------------------- ----- ------ -------- -------- ------- ------"
        )
        .unwrap();

        for elem in &isgn.elements {
            writeln!(
                self.out,
                "// {:20} {:5} {:6} {:8} {:8?} {:7} {:6}",
                elem.name,
                elem.semantic_index,
                elem.component_mask,
                elem.register,
                elem.semantic_type,
                match elem.component_type {
                    RegisterComponentType::Unknown => "NONE",
                    RegisterComponentType::Uint32 => "uint",
                    RegisterComponentType::Int32 => "int",
                    RegisterComponentType::Float32 => "float",
                },
                elem.rw_mask,
            )
            .unwrap();
        }
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "//").unwrap();

        self.out.reset().unwrap();

        Action::Continue
    }

    fn consume_osgn(&mut self, osgn: &dxbc::dr::IOsgnChunk) -> Action {
        self.out.fg(COMMENT_COLOR).unwrap();

        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "// Output signature:").unwrap();
        writeln!(self.out, "//").unwrap();
        writeln!(
            self.out,
            "// Name                 Index   Mask Register SysValue  Format   Used"
        )
        .unwrap();
        writeln!(
            self.out,
            "// -------------------- ----- ------ -------- -------- ------- ------"
        )
        .unwrap();

        for elem in &osgn.elements {
            writeln!(
                self.out,
                "// {:20} {:5} {:6} {:8} {:8?} {:7} {:6}",
                elem.name,
                elem.semantic_index,
                elem.component_mask,
                elem.register,
                elem.semantic_type,
                match elem.component_type {
                    RegisterComponentType::Unknown => "NONE",
                    RegisterComponentType::Uint32 => "uint",
                    RegisterComponentType::Int32 => "int",
                    RegisterComponentType::Float32 => "float",
                },
                elem.rw_mask,
            )
            .unwrap();
        }
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "//").unwrap();

        self.out.reset().unwrap();

        Action::Continue
    }

    fn consume_osg5(&mut self, osg5: &dxbc::dr::Osg5Chunk) -> Action {
        self.out.fg(COMMENT_COLOR).unwrap();

        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "// Output signature:").unwrap();
        writeln!(self.out, "//").unwrap();
        writeln!(
            self.out,
            "// Name                 Index   Mask Register SysValue  Format   Used"
        )
        .unwrap();
        writeln!(
            self.out,
            "// -------------------- ----- ------ -------- -------- ------- ------"
        )
        .unwrap();

        for elem in &osg5.elements {
            writeln!(
                self.out,
                "// {:20} {:5} {:6} {:8} {:8?} {:7} {:6}",
                elem.name,
                elem.semantic_index,
                elem.component_mask,
                elem.register,
                elem.semantic_type,
                match elem.component_type {
                    RegisterComponentType::Unknown => "NONE",
                    RegisterComponentType::Uint32 => "uint",
                    RegisterComponentType::Int32 => "int",
                    RegisterComponentType::Float32 => "float",
                },
                elem.rw_mask,
            )
            .unwrap();
        }
        writeln!(self.out, "//").unwrap();
        writeln!(self.out, "//").unwrap();

        self.out.reset().unwrap();

        Action::Continue
    }

    fn consume_sfi0(&mut self, sfi0: &dxbc::dr::Sfi0Chunk) -> Action {
        self.out.fg(COMMENT_COLOR).unwrap();
        writeln!(self.out, "// Shader Feature Info: 0x{:016X}", sfi0.flags).unwrap();
        self.out.reset().unwrap();
        Action::Continue
    }

    fn consume_shex(&mut self, shex: &dxbc::dr::ShexHeader) -> Action {
        // SHEX header is 8 bytes (version token + length token)
        self.base_offset = 8;

        let shader_type = match shex.program_type {
            0 => "ps",
            1 => "vs",
            2 => "gs",
            3 => "hs",
            4 => "ds",
            5 => "cs",
            _ => "??",
        };

        self.out.fg(COMMENT_COLOR).unwrap();
        write!(self.out, "0x0: ").unwrap();
        self.out.reset().unwrap();
        self.out.fg(OPCODE_COLOR).unwrap();
        writeln!(self.out, "{}_{}_{}", shader_type, shex.major, shex.minor).unwrap();
        self.out.reset().unwrap();

        Action::Continue
    }

    fn consume_instruction(
        &mut self,
        offset: u32,
        instruction: dxbc::dr::SparseInstruction,
    ) -> Action {
        use dxbc::dr::Operands::*;

        let opcode = instruction.opcode;

        match instruction.operands {
            DclGlobalFlags(flags) => {
                self.write_instruction(opcode, offset, "dcl_globalFlags");

                if flags.is_refactoring_allowed() {
                    write!(self.out, "refactoringAllowed").unwrap();
                }
                writeln!(self.out).unwrap();
            }
            DclInput(input) => {
                self.write_instruction(opcode, offset, "dcl_input");
                match input.operand.get_operand_type() {
                    OperandType::Input => {
                        let dim = input.operand.get_index_dimension();
                        if matches!(dim, IndexDimension::D2) {
                            // GS/HS/DS input: v[register][vertex]
                            write!(self.out, "v[").unwrap();
                            self.write_immediate(input.operand.get_immediate(0));
                            write!(self.out, "][").unwrap();
                            self.write_immediate(input.operand.get_immediate(1));
                            write!(self.out, "].").unwrap();
                        } else {
                            write!(self.out, "v{}.", input.get_input_register()).unwrap();
                        }
                    }
                    OperandType::InputCoverageMask => {
                        write!(self.out, "vCoverage").unwrap();
                    }
                    OperandType::InputThreadId => {
                        write!(self.out, "vThreadID.").unwrap();
                    }
                    OperandType::InputThreadGroupId => {
                        write!(self.out, "vThreadGroupID.").unwrap();
                    }
                    OperandType::InputThreadIdInGroup => {
                        write!(self.out, "vThreadIDInGroup.").unwrap();
                    }
                    OperandType::InputThreadIdInGroupFlattened => {
                        write!(self.out, "vThreadIDInGroupFlattened").unwrap();
                    }
                    _ => {
                        write!(self.out, "TODO").unwrap();
                    }
                };
                self.write_mask(input.operand.get_component_mask());
                writeln!(self.out).unwrap();
            }
            DclInputPs(input) => {
                self.write_instruction(opcode, offset, "dcl_input_ps");

                write!(
                    self.out,
                    "{} ",
                    get_interpolation_mode_name(opcode.get_interpolation_mode())
                )
                .unwrap();

                match input.operand.get_operand_type() {
                    OperandType::Input => {
                        write!(self.out, "v{}.", input.get_input_register()).unwrap();
                    }
                    OperandType::InputCoverageMask => {
                        write!(self.out, "vCoverage").unwrap();
                    }
                    _ => {
                        write!(self.out, "TODO").unwrap();
                    }
                };
                self.write_mask(input.operand.get_component_mask());
                writeln!(self.out).unwrap();
            }
            DclInputPsSiv(input) => {
                self.write_instruction(opcode, offset, "dcl_input_ps_siv");
                write!(
                    self.out,
                    "{} ",
                    get_interpolation_mode_name(opcode.get_interpolation_mode())
                )
                .unwrap();
                match input.operand.get_operand_type() {
                    OperandType::Input => {
                        write!(self.out, "v{}.", input.get_input_register()).unwrap();
                    }
                    OperandType::InputCoverageMask => {
                        write!(self.out, "vCoverage").unwrap();
                    }
                    _ => {
                        write!(self.out, "TODO").unwrap();
                    }
                };
                self.write_mask(input.operand.get_component_mask());

                writeln!(
                    self.out,
                    ", {}",
                    get_name_token_name(input.get_system_name())
                )
                .unwrap();
            }
            DclInputPsSgv(input) => {
                self.write_instruction(opcode, offset, "dcl_input_ps_sgv");
                write!(
                    self.out,
                    "{} ",
                    get_interpolation_mode_name(opcode.get_interpolation_mode())
                )
                .unwrap();
                match input.operand.get_operand_type() {
                    OperandType::Input => {
                        write!(self.out, "v{}.", input.get_input_register()).unwrap();
                    }
                    OperandType::InputCoverageMask => {
                        write!(self.out, "vCoverage").unwrap();
                    }
                    _ => {
                        write!(self.out, "TODO").unwrap();
                    }
                };
                self.write_mask(input.operand.get_component_mask());

                writeln!(
                    self.out,
                    ", {}",
                    get_name_token_name(input.get_system_name())
                )
                .unwrap();
            }
            DclOutput(output) => {
                self.write_instruction(opcode, offset, "dcl_output");
                match output.operand.get_operand_type() {
                    OperandType::Output => {
                        write!(self.out, "o{}.", output.get_output_register()).unwrap();
                        self.write_mask(output.operand.get_component_mask());
                    }
                    OperandType::OutputDepth => {
                        write!(self.out, "oDepth").unwrap();
                    }
                    OperandType::OutputDepthGreaterEqual => {
                        write!(self.out, "oDepthGE").unwrap();
                    }
                    OperandType::OutputDepthLessEqual => {
                        write!(self.out, "oDepthLE").unwrap();
                    }
                    OperandType::OutputCoverageMask => {
                        write!(self.out, "oMask").unwrap();
                    }
                    _ => {
                        write!(self.out, "?").unwrap();
                    }
                }
                writeln!(self.out).unwrap();
            }
            DclConstantBuffer(cb) => {
                self.write_instruction(opcode, offset, "dcl_constantbuffer");

                writeln!(
                    self.out,
                    "CB{}[{}], {}",
                    cb.get_binding(),
                    cb.get_size(),
                    get_cb_access_pattern_name(cb.get_access_pattern())
                )
                .unwrap();
            }
            DclResource(resource) => {
                self.begin_instruction(opcode, offset, "dcl_resource");
                write!(
                    self.out,
                    "{}",
                    match opcode.get_resource_dimension() {
                        ResourceDimension::Buffer => "_buffer",
                        ResourceDimension::Texture1D => "_texture1d",
                        ResourceDimension::Texture2D => "_texture2d",
                        ResourceDimension::Texture3D => "_texture3d",
                        ResourceDimension::TextureCube => "_texturecube",
                        ResourceDimension::TextureCubeArray => "_texturecubearray",
                        ResourceDimension::Texture2DMS => "_texture2dms",
                        ResourceDimension::Texture1DArray => "_texture1darray",
                        ResourceDimension::Texture2DArray => "_texture2darray",
                        ResourceDimension::Texture2DMSArray => "_texture2dmsarray",
                        _ => "",
                    }
                )
                .unwrap();
                self.end_instruction();

                self.write_resource_return_type(opcode, resource.return_type);
                writeln!(self.out, " t{}", resource.get_register()).unwrap();
            }
            DclSampler(sampler) => {
                self.write_instruction(opcode, offset, "dcl_sampler");

                write!(self.out, "s{}, ", sampler.get_register()).unwrap();
                writeln!(
                    self.out,
                    "{}",
                    get_sampler_mode_name(opcode.get_sampler_mode())
                )
                .unwrap();
            }
            DclTemps(temps) => {
                self.write_instruction(opcode, offset, "dcl_temps");

                writeln!(self.out, "{}", temps.register_count).unwrap();
            }
            DclIndexableTemp(temps) => {
                self.write_instruction(opcode, offset, "dcl_indexableTemp");

                writeln!(
                    self.out,
                    "x{}[{}], {}",
                    temps.register_index, temps.register_count, temps.num_components
                )
                .unwrap();
            }
            DclOutputSiv(siv) => {
                self.write_instruction(opcode, offset, "dcl_output_siv");
                write!(self.out, "o{}.", siv.get_output_register()).unwrap();
                self.write_mask(siv.operand.get_component_mask());
                writeln!(self.out, ", {}", get_name_token_name(siv.get_system_name())).unwrap();
            }
            Add(add) => {
                self.write_instruction_sat(opcode, offset, "add");
                self.write_operands(&[add.dst, add.a, add.b], ImmediateFormat::Float);
            }
            And(and) => {
                self.write_instruction(opcode, offset, "and");
                self.write_operands(&[and.dst, and.a, and.b], ImmediateFormat::Hex);
            }
            Mul(mul) => {
                self.write_instruction_sat(opcode, offset, "mul");
                self.write_operands(&[mul.dst, mul.a, mul.b], ImmediateFormat::Float);
            }
            Mad(mad) => {
                self.write_instruction_sat(opcode, offset, "mad");
                self.write_operands(&[mad.dst, mad.a, mad.b, mad.c], ImmediateFormat::Float);
            }
            Mov(mov) => {
                self.write_instruction_sat(opcode, offset, "mov");
                self.write_operands(&[mov.dst, mov.src], ImmediateFormat::FloatCompact);
            }
            Itof(itof) => {
                self.write_instruction(opcode, offset, "itof");
                self.write_operand(&itof.dst, ImmediateFormat::Float);
                write!(self.out, ", ").unwrap();
                self.write_operand(&itof.src, ImmediateFormat::SignedInt);
                writeln!(self.out).unwrap();
            }
            Utof(utof) => {
                self.write_instruction(opcode, offset, "utof");
                self.write_operand(&utof.dst, ImmediateFormat::Float);
                write!(self.out, ", ").unwrap();
                self.write_operand(&utof.src, ImmediateFormat::UnsignedInt);
                writeln!(self.out).unwrap();
            }
            Ftou(ftou) => {
                self.write_instruction(opcode, offset, "ftou");
                self.write_operands(&[ftou.dst, ftou.src], ImmediateFormat::Float);
            }
            If(i) => {
                self.begin_instruction(opcode, offset, "if");
                write!(
                    self.out,
                    "_{}",
                    get_test_boolean_name(opcode.get_test_type())
                )
                .unwrap();
                self.end_instruction();
                self.write_operands(&[i.src], ImmediateFormat::Float);

                self.indent += 1;
            }
            Else => {
                self.indent -= 1;
                self.write_instruction(opcode, offset, "else");
                self.indent += 1;

                writeln!(self.out).unwrap();
            }
            EndIf => {
                self.indent -= 1;
                self.write_instruction(opcode, offset, "endif");

                writeln!(self.out).unwrap();
            }

            Loop => {
                self.write_instruction(opcode, offset, "loop");
                self.indent += 1;

                writeln!(self.out).unwrap();
            }
            EndLoop => {
                self.indent -= 1;
                self.write_instruction(opcode, offset, "endloop");

                writeln!(self.out).unwrap();
            }
            Switch(s) => {
                self.write_instruction(opcode, offset, "switch");
                self.write_operands(&[s.src], ImmediateFormat::SignedInt);
                self.indent += 1;
            }
            Case(c) => {
                self.indent -= 1;
                self.write_instruction(opcode, offset, "case");
                self.write_operands(&[c.src], ImmediateFormat::SignedInt);
                self.indent += 1;
            }
            Default => {
                self.indent -= 1;
                self.write_instruction(opcode, offset, "default");
                self.indent += 1;
                writeln!(self.out).unwrap();
            }
            EndSwitch => {
                self.indent -= 1;
                self.write_instruction(opcode, offset, "endswitch");
                writeln!(self.out).unwrap();
            }
            Break => {
                self.write_instruction(opcode, offset, "break");

                writeln!(self.out).unwrap();
            }
            BreakC(breakc) => {
                self.begin_instruction(opcode, offset, "breakc");
                write!(
                    self.out,
                    "_{}",
                    get_test_boolean_name(opcode.get_test_type())
                )
                .unwrap();
                self.end_instruction();

                self.write_operands(&[breakc.src], ImmediateFormat::Float);
            }
            Sample(sample) => {
                self.begin_instruction(opcode, offset, "sample");
                self.write_indexable_suffix(opcode);
                self.end_instruction();

                self.write_operands(
                    &[
                        sample.dst,
                        sample.src_address,
                        sample.src_resource,
                        sample.src_sampler,
                    ],
                    ImmediateFormat::Float,
                );
            }
            SampleL(sample) => {
                self.begin_instruction(opcode, offset, "sample_l");
                self.write_indexable_suffix(opcode);
                self.end_instruction();

                self.write_operands(
                    &[
                        sample.dst,
                        sample.src_address,
                        sample.src_resource,
                        sample.src_sampler,
                        sample.src_lod,
                    ],
                    ImmediateFormat::Float,
                );
            }
            Ret => {
                self.write_instruction(opcode, offset, "ret");
                writeln!(self.out).unwrap();
            }
            Div(div) => {
                self.write_instruction_sat(opcode, offset, "div");
                self.write_operands(&[div.dst, div.a, div.b], ImmediateFormat::Float);
            }
            Dp2(dp2) => {
                self.write_instruction_sat(opcode, offset, "dp2");
                self.write_operands(&[dp2.dst, dp2.a, dp2.b], ImmediateFormat::Float);
            }
            Dp3(dp3) => {
                self.write_instruction_sat(opcode, offset, "dp3");
                self.write_operands(&[dp3.dst, dp3.a, dp3.b], ImmediateFormat::Float);
            }
            Dp4(dp4) => {
                self.write_instruction_sat(opcode, offset, "dp4");
                self.write_operands(&[dp4.dst, dp4.a, dp4.b], ImmediateFormat::Float);
            }
            Frc(frc) => {
                self.write_instruction_sat(opcode, offset, "frc");
                self.write_operands(&[frc.dst, frc.src], ImmediateFormat::Float);
            }
            Ftoi(ftoi) => {
                self.write_instruction(opcode, offset, "ftoi");
                self.write_operands(&[ftoi.dst, ftoi.src], ImmediateFormat::Float);
            }
            Iadd(iadd) => {
                self.write_instruction(opcode, offset, "iadd");
                self.write_operands(&[iadd.dst, iadd.a, iadd.b], ImmediateFormat::Hex);
            }
            Ieq(ieq) => {
                self.write_instruction(opcode, offset, "ieq");
                self.write_operands(&[ieq.dst, ieq.a, ieq.b], ImmediateFormat::UnsignedInt);
            }
            Ige(ige) => {
                self.write_instruction(opcode, offset, "ige");
                self.write_operands(&[ige.dst, ige.a, ige.b], ImmediateFormat::SignedInt);
            }
            Ilt(ilt) => {
                self.write_instruction(opcode, offset, "ilt");
                self.write_operands(&[ilt.dst, ilt.a, ilt.b], ImmediateFormat::SignedInt);
            }
            Ine(ine) => {
                self.write_instruction(opcode, offset, "ine");
                self.write_operands(&[ine.dst, ine.a, ine.b], ImmediateFormat::UnsignedInt);
            }
            Ld(ld) => {
                self.begin_instruction(opcode, offset, "ld");
                self.write_indexable_suffix(opcode);
                self.end_instruction();
                self.write_operands(
                    &[ld.dst, ld.src_address, ld.src_resource],
                    ImmediateFormat::Float,
                );
            }
            DclInputSgv(sgv) => {
                self.write_instruction(opcode, offset, "dcl_input_sgv");
                match sgv.operand.get_operand_type() {
                    OperandType::Input => {
                        write!(self.out, "v{}.", sgv.get_input_register()).unwrap();
                    }
                    _ => {
                        write!(self.out, "TODO").unwrap();
                    }
                };
                self.write_mask(sgv.operand.get_component_mask());
                writeln!(self.out, ", {}", get_name_token_name(sgv.get_system_name())).unwrap();
            }
            Imul(imul) => {
                self.write_instruction(opcode, offset, "imul");
                self.write_operands(
                    &[imul.dst_hi, imul.dst_lo, imul.a, imul.b],
                    ImmediateFormat::Hex,
                );
            }
            Ishl(ishl) => {
                self.write_instruction(opcode, offset, "ishl");
                self.write_operands(&[ishl.dst, ishl.a, ishl.b], ImmediateFormat::SignedInt);
            }
            Ishr(ishr) => {
                self.write_instruction(opcode, offset, "ishr");
                self.write_operands(&[ishr.dst, ishr.a, ishr.b], ImmediateFormat::SignedInt);
            }
            LdMs(ldms) => {
                self.begin_instruction(opcode, offset, "ld_ms");
                self.write_indexable_suffix(opcode);
                self.end_instruction();
                self.write_operands(
                    &[
                        ldms.dst,
                        ldms.src_address,
                        ldms.src_resource,
                        ldms.sample_index,
                    ],
                    ImmediateFormat::Float,
                );
            }
            Lt(lt) => {
                self.write_instruction(opcode, offset, "lt");
                self.write_operands(&[lt.dst, lt.a, lt.b], ImmediateFormat::Float);
            }
            Ge(ge) => {
                self.write_instruction(opcode, offset, "ge");
                self.write_operands(&[ge.dst, ge.a, ge.b], ImmediateFormat::Float);
            }
            Eq(eq) => {
                self.write_instruction(opcode, offset, "eq");
                self.write_operands(&[eq.dst, eq.a, eq.b], ImmediateFormat::Float);
            }
            Ne(ne) => {
                self.write_instruction(opcode, offset, "ne");
                self.write_operands(&[ne.dst, ne.a, ne.b], ImmediateFormat::Float);
            }
            Movc(movc) => {
                self.write_instruction_sat(opcode, offset, "movc");
                self.write_operands(
                    &[movc.dst, movc.condition, movc.src_true, movc.src_false],
                    ImmediateFormat::FloatCompact,
                );
            }
            Or(or) => {
                self.write_instruction(opcode, offset, "or");
                self.write_operands(&[or.dst, or.a, or.b], ImmediateFormat::Hex);
            }
            Xor(xor) => {
                self.write_instruction(opcode, offset, "xor");
                self.write_operands(&[xor.dst, xor.a, xor.b], ImmediateFormat::Hex);
            }
            Not(not) => {
                self.write_instruction(opcode, offset, "not");
                self.write_operands(&[not.dst, not.src], ImmediateFormat::Hex);
            }
            Sqrt(sqrt) => {
                self.write_instruction_sat(opcode, offset, "sqrt");
                self.write_operands(&[sqrt.dst, sqrt.src], ImmediateFormat::Float);
            }
            Rsq(rsq) => {
                self.write_instruction_sat(opcode, offset, "rsq");
                self.write_operands(&[rsq.dst, rsq.src], ImmediateFormat::Float);
            }
            Min(min) => {
                self.write_instruction_sat(opcode, offset, "min");
                self.write_operands(&[min.dst, min.a, min.b], ImmediateFormat::Float);
            }
            Max(max) => {
                self.write_instruction_sat(opcode, offset, "max");
                self.write_operands(&[max.dst, max.a, max.b], ImmediateFormat::Float);
            }
            RoundNe(round) => {
                self.write_instruction(opcode, offset, "round_ne");
                self.write_operands(&[round.dst, round.src], ImmediateFormat::Float);
            }
            RoundNi(round) => {
                self.write_instruction(opcode, offset, "round_ni");
                self.write_operands(&[round.dst, round.src], ImmediateFormat::Float);
            }
            RoundPi(round) => {
                self.write_instruction(opcode, offset, "round_pi");
                self.write_operands(&[round.dst, round.src], ImmediateFormat::Float);
            }
            RoundZ(round) => {
                self.write_instruction(opcode, offset, "round_z");
                self.write_operands(&[round.dst, round.src], ImmediateFormat::Float);
            }
            Sincos(sincos) => {
                self.write_instruction(opcode, offset, "sincos");
                self.write_operands(
                    &[sincos.dst_sin, sincos.dst_cos, sincos.src],
                    ImmediateFormat::Float,
                );
            }
            Exp(exp) => {
                self.write_instruction_sat(opcode, offset, "exp");
                self.write_operands(&[exp.dst, exp.src], ImmediateFormat::Float);
            }
            Log(log) => {
                self.write_instruction_sat(opcode, offset, "log");
                self.write_operands(&[log.dst, log.src], ImmediateFormat::Float);
            }
            DerivRtx(deriv) => {
                self.write_instruction(opcode, offset, "deriv_rtx");
                self.write_operands(&[deriv.dst, deriv.src], ImmediateFormat::Float);
            }
            DerivRty(deriv) => {
                self.write_instruction(opcode, offset, "deriv_rty");
                self.write_operands(&[deriv.dst, deriv.src], ImmediateFormat::Float);
            }
            Discard(discard) => {
                self.begin_instruction(opcode, offset, "discard");
                write!(
                    self.out,
                    "_{}",
                    get_test_boolean_name(opcode.get_test_type())
                )
                .unwrap();
                self.end_instruction();
                self.write_operands(&[discard.src], ImmediateFormat::Float);
            }
            Imad(imad) => {
                self.write_instruction(opcode, offset, "imad");
                self.write_operands(&[imad.dst, imad.a, imad.b, imad.c], ImmediateFormat::Hex);
            }
            Rcp(rcp) => {
                self.write_instruction_sat(opcode, offset, "rcp");
                self.write_operands(&[rcp.dst, rcp.src], ImmediateFormat::Float);
            }
            DerivRtxCoarse(deriv) => {
                self.write_instruction(opcode, offset, "deriv_rtx_coarse");
                self.write_operands(&[deriv.dst, deriv.src], ImmediateFormat::Float);
            }
            DerivRtyCoarse(deriv) => {
                self.write_instruction(opcode, offset, "deriv_rty_coarse");
                self.write_operands(&[deriv.dst, deriv.src], ImmediateFormat::Float);
            }
            DerivRtxFine(deriv) => {
                self.write_instruction(opcode, offset, "deriv_rtx_fine");
                self.write_operands(&[deriv.dst, deriv.src], ImmediateFormat::Float);
            }
            DerivRtyFine(deriv) => {
                self.write_instruction(opcode, offset, "deriv_rty_fine");
                self.write_operands(&[deriv.dst, deriv.src], ImmediateFormat::Float);
            }
            DclResourceStructured(res) => {
                self.write_instruction(opcode, offset, "dcl_resource_structured");
                self.write_operand(&res.operand, ImmediateFormat::UnsignedInt);
                writeln!(self.out, ", {}", res.stride).unwrap();
            }
            LdStructured(ld) => {
                self.begin_instruction(opcode, offset, "ld_structured");
                self.write_indexable_suffix(opcode);
                self.end_instruction();
                // dst, src_address (int), src_byte_offset (int), src_resource
                self.write_operand(&ld.dst, ImmediateFormat::Float);
                write!(self.out, ", ").unwrap();
                self.write_operand(&ld.src_address, ImmediateFormat::UnsignedInt);
                write!(self.out, ", ").unwrap();
                self.write_operand(&ld.src_byte_offset, ImmediateFormat::UnsignedInt);
                write!(self.out, ", ").unwrap();
                self.write_operand(&ld.src_resource, ImmediateFormat::Float);
                writeln!(self.out).unwrap();
            }
            SampleB(sample) => {
                self.begin_instruction(opcode, offset, "sample_b");
                self.write_indexable_suffix(opcode);
                self.end_instruction();
                self.write_operands(
                    &[
                        sample.dst,
                        sample.src_address,
                        sample.src_resource,
                        sample.src_sampler,
                        sample.src_bias,
                    ],
                    ImmediateFormat::Float,
                );
            }
            Ult(ult) => {
                self.write_instruction(opcode, offset, "ult");
                self.write_operands(&[ult.dst, ult.a, ult.b], ImmediateFormat::Hex);
            }
            Uge(uge) => {
                self.write_instruction(opcode, offset, "uge");
                self.write_operands(&[uge.dst, uge.a, uge.b], ImmediateFormat::Hex);
            }
            Ushr(ushr) => {
                self.write_instruction(opcode, offset, "ushr");
                self.write_operands(&[ushr.dst, ushr.a, ushr.b], ImmediateFormat::UnsignedInt);
            }
            Bfi(bfi) => {
                self.write_instruction(opcode, offset, "bfi");
                self.write_operands(
                    &[bfi.dst, bfi.width, bfi.offset, bfi.src0, bfi.src1],
                    ImmediateFormat::UnsignedInt,
                );
            }
            DclThreadGroup(tg) => {
                self.write_instruction(opcode, offset, "dcl_thread_group");
                writeln!(self.out, "{}, {}, {}", tg.x, tg.y, tg.z).unwrap();
            }
            DclUavTyped(uav) => {
                self.begin_instruction(opcode, offset, "dcl_uav_typed");
                write!(
                    self.out,
                    "{}",
                    match opcode.get_resource_dimension() {
                        ResourceDimension::Texture1D => "_texture1d",
                        ResourceDimension::Texture2D => "_texture2d",
                        ResourceDimension::Texture3D => "_texture3d",
                        ResourceDimension::TextureCube => "_texturecube",
                        ResourceDimension::TextureCubeArray => "_texturecubearray",
                        ResourceDimension::Texture2DMS => "_texture2dms",
                        ResourceDimension::Texture1DArray => "_texture1darray",
                        ResourceDimension::Texture2DArray => "_texture2darray",
                        ResourceDimension::Texture2DMSArray => "_texture2dmsarray",
                        ResourceDimension::Buffer => "_buffer",
                        _ => "",
                    }
                )
                .unwrap();
                self.end_instruction();
                self.write_resource_return_type(opcode, uav.return_type);
                write!(self.out, " ").unwrap();
                self.write_operand(&uav.operand, ImmediateFormat::Float);
                writeln!(self.out).unwrap();
            }
            DclTgsmStructured(tgsm) => {
                self.write_instruction(opcode, offset, "dcl_tgsm_structured");
                self.write_operand(&tgsm.operand, ImmediateFormat::UnsignedInt);
                writeln!(self.out, ", {}, {}", tgsm.stride, tgsm.count).unwrap();
            }
            LdUavTyped(ld) => {
                self.begin_instruction(opcode, offset, "ld_uav_typed");
                self.write_indexable_suffix(opcode);
                self.end_instruction();
                self.write_operands(
                    &[ld.dst, ld.src_address, ld.src_uav],
                    ImmediateFormat::Float,
                );
            }
            StoreUavTyped(store) => {
                self.write_instruction(opcode, offset, "store_uav_typed");
                self.write_operands(
                    &[store.dst_uav, store.dst_address, store.src],
                    ImmediateFormat::Float,
                );
            }
            LdRaw(ld) => {
                self.write_instruction(opcode, offset, "ld_raw");
                self.write_operands(
                    &[ld.dst, ld.src_byte_offset, ld.src_resource],
                    ImmediateFormat::Float,
                );
            }
            StoreRaw(store) => {
                self.write_instruction(opcode, offset, "store_raw");
                self.write_operands(
                    &[store.dst_resource, store.dst_byte_offset, store.src],
                    ImmediateFormat::Float,
                );
            }
            StoreStructured(store) => {
                self.write_instruction(opcode, offset, "store_structured");
                // dst, dst_address (int), dst_byte_offset (int), src (float)
                self.write_operand(&store.dst, ImmediateFormat::Float);
                write!(self.out, ", ").unwrap();
                self.write_operand(&store.dst_address, ImmediateFormat::UnsignedInt);
                write!(self.out, ", ").unwrap();
                self.write_operand(&store.dst_byte_offset, ImmediateFormat::UnsignedInt);
                write!(self.out, ", ").unwrap();
                self.write_operand(&store.src, ImmediateFormat::Float);
                writeln!(self.out).unwrap();
            }
            ImmAtomicIadd(atomic) => {
                self.write_instruction(opcode, offset, "imm_atomic_iadd");
                self.write_operands(
                    &[atomic.dst, atomic.dst_uav, atomic.dst_address, atomic.src],
                    ImmediateFormat::SignedInt,
                );
            }
            Sync(sync) => {
                self.begin_instruction(opcode, offset, "sync");
                // Parse sync flags from the opcode
                let flags = sync.flags;
                if (flags >> 11) & 1 != 0 {
                    write!(self.out, "_g").unwrap();
                }
                if (flags >> 12) & 1 != 0 {
                    write!(self.out, "_t").unwrap();
                }
                if (flags >> 13) & 1 != 0 {
                    write!(self.out, "_uglobal").unwrap();
                }
                if (flags >> 14) & 1 != 0 {
                    write!(self.out, "_ugroup").unwrap();
                }
                writeln!(self.out).unwrap();
            }
            Imax(imax) => {
                self.write_instruction(opcode, offset, "imax");
                self.write_operands(&[imax.dst, imax.a, imax.b], ImmediateFormat::SignedInt);
            }
            Imin(imin) => {
                self.write_instruction(opcode, offset, "imin");
                self.write_operands(&[imin.dst, imin.a, imin.b], ImmediateFormat::SignedInt);
            }
            SampleClz(sample) => {
                self.begin_instruction(opcode, offset, "sample_c_lz");
                self.write_indexable_suffix(opcode);
                self.end_instruction();
                self.write_operands(
                    &[
                        sample.dst,
                        sample.src_address,
                        sample.src_resource,
                        sample.src_sampler,
                        sample.src_ref_value,
                    ],
                    ImmediateFormat::Float,
                );
            }
            DclGsOutputPrimitiveTopology(topo) => {
                self.write_instruction(opcode, offset, "dcl_outputtopology");
                let name = match topo.topology {
                    1 => "pointlist",
                    2 => "linelist",
                    3 => "linestrip",
                    4 => "trianglelist",
                    5 => "trianglestrip",
                    _ => "unknown",
                };
                writeln!(self.out, "{}", name).unwrap();
            }
            DclGsInputPrimitive(prim) => {
                self.write_instruction(opcode, offset, "dcl_inputprimitive");
                let name = match prim.primitive {
                    1 => "point",
                    2 => "line",
                    3 => "triangle",
                    4 => "line_adj",
                    5 => "triangle_adj",
                    _ => "unknown",
                };
                writeln!(self.out, "{}", name).unwrap();
            }
            DclMaxOutputVertexCount(count) => {
                self.write_instruction(opcode, offset, "dcl_maxout");
                writeln!(self.out, "{}", count.count).unwrap();
            }
            HsControlPointPhase => {
                self.write_instruction(opcode, offset, "hs_control_point_phase");
                writeln!(self.out).unwrap();
            }
            EmitStream(emit) => {
                self.write_instruction(opcode, offset, "emit_stream");
                if let Some(Immediate::U32(idx)) = emit.stream.get_immediates().first() {
                    writeln!(self.out, "m{}", idx).unwrap();
                } else {
                    writeln!(self.out, "m0").unwrap();
                }
            }
            CutStream(cut) => {
                self.write_instruction(opcode, offset, "cut_stream");
                if let Some(Immediate::U32(idx)) = cut.stream.get_immediates().first() {
                    writeln!(self.out, "m{}", idx).unwrap();
                } else {
                    writeln!(self.out, "m0").unwrap();
                }
            }
            F32toF16(f32tof16) => {
                self.write_instruction(opcode, offset, "f32tof16");
                self.write_operands(&[f32tof16.dst, f32tof16.src], ImmediateFormat::Float);
            }
            F16toF32(f16tof32) => {
                self.write_instruction(opcode, offset, "f16tof32");
                self.write_operands(&[f16tof32.dst, f16tof32.src], ImmediateFormat::Float);
            }
            DclStream(stream) => {
                self.write_instruction(opcode, offset, "dcl_stream");
                if let Some(Immediate::U32(idx)) = stream.stream.get_immediates().first() {
                    writeln!(self.out, "m{}", idx).unwrap();
                } else {
                    writeln!(self.out, "m0").unwrap();
                }
            }
            Call(call) => {
                self.write_instruction(opcode, offset, "call");
                self.write_operands(&[call.label], ImmediateFormat::UnsignedInt);
            }
            CallC(callc) => {
                self.begin_instruction(opcode, offset, "callc");
                write!(
                    self.out,
                    "_{}",
                    get_test_boolean_name(opcode.get_test_type())
                )
                .unwrap();
                self.end_instruction();
                self.write_operands(&[callc.src, callc.label], ImmediateFormat::UnsignedInt);
            }
            Continue => {
                self.write_instruction(opcode, offset, "continue");
                writeln!(self.out).unwrap();
            }
            ContinueC(continuec) => {
                self.begin_instruction(opcode, offset, "continuec");
                write!(
                    self.out,
                    "_{}",
                    get_test_boolean_name(opcode.get_test_type())
                )
                .unwrap();
                self.end_instruction();
                self.write_operands(&[continuec.src], ImmediateFormat::Float);
            }
            Emit => {
                self.write_instruction(opcode, offset, "emit");
                writeln!(self.out).unwrap();
            }
            Cut => {
                self.write_instruction(opcode, offset, "cut");
                writeln!(self.out).unwrap();
            }
            Umax(umax) => {
                self.write_instruction(opcode, offset, "umax");
                self.write_operands(&[umax.dst, umax.a, umax.b], ImmediateFormat::UnsignedInt);
            }
            Umin(umin) => {
                self.write_instruction(opcode, offset, "umin");
                self.write_operands(&[umin.dst, umin.a, umin.b], ImmediateFormat::UnsignedInt);
            }
            Ubfe(ubfe) => {
                self.write_instruction(opcode, offset, "ubfe");
                self.write_operands(
                    &[ubfe.dst, ubfe.width, ubfe.offset, ubfe.src],
                    ImmediateFormat::Hex,
                );
            }
            DclTgsmRaw(tgsm) => {
                self.write_instruction(opcode, offset, "dcl_tgsm_raw");
                self.write_operand(&tgsm.operand, ImmediateFormat::UnsignedInt);
                writeln!(self.out, ", {}", tgsm.byte_count).unwrap();
            }
            Ineg(ineg) => {
                self.write_instruction(opcode, offset, "ineg");
                self.write_operands(&[ineg.dst, ineg.src], ImmediateFormat::SignedInt);
            }
            Udiv(udiv) => {
                self.write_instruction(opcode, offset, "udiv");
                self.write_operands(
                    &[udiv.dst_quotient, udiv.dst_remainder, udiv.a, udiv.b],
                    ImmediateFormat::UnsignedInt,
                );
            }
            CustomData(data) => {
                let instr_name = if data.class == 3 {
                    "dcl_immediateConstantBuffer"
                } else {
                    "customdata"
                };
                self.write_instruction(opcode, offset, instr_name);
                if data.class != 3 {
                    let class_name = match data.class {
                        0 => "comment",
                        1 => "debuginfo",
                        2 => "opaque",
                        4 => "shaderMessage",
                        _ => "unknown",
                    };
                    writeln!(self.out, "{} {{ {} DWORDs }}", class_name, data.length).unwrap();
                } else {
                    writeln!(self.out, "{{ {} DWORDs }}", data.length).unwrap();
                }
            }
            _ => {
                println!("  {:?}", instruction);
            }
        }

        self.out.reset().unwrap();

        Action::Continue
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();

    let shader_bytes: Vec<u8> = if args.len() > 1 {
        fs::read(&args[1]).expect("Failed to read file")
    } else {
        include_bytes!("../assembled.dxbc").to_vec()
    };

    let start = 0x4;
    let checksum = [
        LittleEndian::read_u32(&shader_bytes[start..]),
        LittleEndian::read_u32(&shader_bytes[start + 4..]),
        LittleEndian::read_u32(&shader_bytes[start + 8..]),
        LittleEndian::read_u32(&shader_bytes[start + 12..]),
    ];
    println!("Real Checksum: {:?}", checksum);
    println!("???? Checksum: {:?}", dxbc::checksum(&shader_bytes));

    let mut consumer = DisasmConsumer::new();
    let mut parser = Parser::new(&shader_bytes, &mut consumer);

    parser.parse().unwrap();
}
