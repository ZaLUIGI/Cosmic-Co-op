//! `printf`-style formatting of guest strings with guest variadic arguments, used to show the
//! game's own debug output.

use sb4_runtime::{Cpu, Mem};

/// Reads variadic arguments the way the guest ABI passes them: integers in r3–r10, doubles in
/// f1–f8, the rest on the caller's stack.
pub struct GuestArgs<'a> {
    cpu: &'a Cpu,
    gpr: usize,
    fpr: usize,
    stack: u32,
}

impl<'a> GuestArgs<'a> {
    /// `first_gpr` is the register holding the first variadic argument (r4 for `f(fmt, ...)`).
    pub fn new(cpu: &'a Cpu, first_gpr: usize) -> Self {
        GuestArgs { cpu, gpr: first_gpr, fpr: 1, stack: cpu.r[1].wrapping_add(8) }
    }

    fn stack_word(&mut self) -> u32 {
        let v = if Mem::is_ram(self.stack, 4) { self.cpu.mem.r32(self.stack) } else { 0 };
        self.stack = self.stack.wrapping_add(4);
        v
    }

    pub fn next_u32(&mut self) -> u32 {
        if self.gpr <= 10 {
            self.gpr += 1;
            self.cpu.r[self.gpr - 1]
        } else {
            self.stack_word()
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        // 64-bit values use an odd/even register pair, or an 8-byte aligned stack slot.
        if self.gpr % 2 == 0 {
            self.gpr += 1;
        }
        if self.gpr <= 9 {
            let hi = self.next_u32() as u64;
            hi << 32 | self.next_u32() as u64
        } else {
            self.gpr = 11;
            self.stack = (self.stack + 7) & !7;
            let hi = self.stack_word() as u64;
            hi << 32 | self.stack_word() as u64
        }
    }

    pub fn next_f64(&mut self) -> f64 {
        if self.fpr <= 8 {
            self.fpr += 1;
            self.cpu.f[self.fpr - 1].0
        } else {
            self.stack = (self.stack + 7) & !7;
            let hi = self.stack_word() as u64;
            f64::from_bits(hi << 32 | self.stack_word() as u64)
        }
    }
}

fn pad(out: &mut String, text: &str, width: usize, left: bool, zero: bool) {
    let len = text.chars().count();
    if len >= width {
        out.push_str(text);
    } else if left {
        out.push_str(text);
        out.extend(std::iter::repeat_n(' ', width - len));
    } else if zero {
        let (sign, digits) = match text.strip_prefix('-') {
            Some(rest) => ("-", rest),
            None => ("", text),
        };
        out.push_str(sign);
        out.extend(std::iter::repeat_n('0', width - len));
        out.push_str(digits);
    } else {
        out.extend(std::iter::repeat_n(' ', width - len));
        out.push_str(text);
    }
}

/// Formats the guest string at `format` with arguments from `args`.
pub fn format(mem: Mem, format: u32, args: &mut GuestArgs) -> String {
    let fmt: Vec<char> = mem.read_cstr(format, 2048).chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c != '%' {
            out.push(c);
            continue;
        }
        let (mut left, mut zero, mut plus, mut alt) = (false, false, false, false);
        while let Some(&f) = fmt.get(i) {
            match f {
                '-' => left = true,
                '0' => zero = true,
                '+' => plus = true,
                '#' => alt = true,
                ' ' => {}
                _ => break,
            }
            i += 1;
        }
        // (A width or precision the game passes, `*`, may be below nought: as C has it, a width
        // then asks for the text on the left, and a precision is as if none were given. Neither
        // is let past a page of text.)
        const MOST: i64 = 4096;
        let number = |i: &mut usize, args: &mut GuestArgs| -> Option<i64> {
            if fmt.get(*i) == Some(&'*') {
                *i += 1;
                return Some(args.next_u32() as i32 as i64);
            }
            let start = *i;
            while fmt.get(*i).is_some_and(|d| d.is_ascii_digit()) {
                *i += 1;
            }
            fmt[start..*i].iter().collect::<String>().parse::<i64>().ok()
        };
        let width = number(&mut i, args).unwrap_or(0);
        if width < 0 {
            left = true;
        }
        let width = width.unsigned_abs().min(MOST as u64) as usize;
        let precision = if fmt.get(i) == Some(&'.') {
            i += 1;
            number(&mut i, args).unwrap_or(0).try_into().ok().map(|p: usize| p.min(MOST as usize))
        } else {
            None
        };
        let mut long_long = false;
        while let Some(&l) = fmt.get(i) {
            match l {
                'l' if fmt.get(i + 1) == Some(&'l') => {
                    long_long = true;
                    i += 1;
                }
                'L' | 'q' => long_long = true,
                'h' | 'l' | 'z' | 't' | 'j' => {}
                _ => break,
            }
            i += 1;
        }
        let Some(&conv) = fmt.get(i) else { break };
        i += 1;
        let text = match conv {
            '%' => "%".to_string(),
            'd' | 'i' => {
                let v = if long_long { args.next_u64() as i64 } else { args.next_u32() as i32 as i64 };
                if plus && v >= 0 { format!("+{v}") } else { v.to_string() }
            }
            'u' => (if long_long { args.next_u64() } else { args.next_u32() as u64 }).to_string(),
            'x' | 'X' | 'p' => {
                let v = if long_long { args.next_u64() } else { args.next_u32() as u64 };
                let digits = if conv == 'X' { format!("{v:X}") } else { format!("{v:x}") };
                if alt || conv == 'p' { format!("0x{digits}") } else { digits }
            }
            'o' => format!("{:o}", args.next_u32()),
            'c' => char::from(args.next_u32() as u8).to_string(),
            's' => {
                let ptr = args.next_u32();
                let s = if ptr == 0 { "(null)".to_string() } else { mem.read_cstr(ptr, 1024) };
                match precision {
                    Some(p) => s.chars().take(p).collect(),
                    None => s,
                }
            }
            'f' | 'F' => format!("{:.*}", precision.unwrap_or(6), args.next_f64()),
            'e' | 'E' => format!("{:.*e}", precision.unwrap_or(6), args.next_f64()),
            'g' | 'G' => format!("{}", args.next_f64()),
            'n' => {
                args.next_u32();
                String::new()
            }
            other => format!("%{other}"),
        };
        let zero_pad = zero && !left && !matches!(conv, 's' | 'c');
        let text = match (conv, precision) {
            ('d' | 'i' | 'u' | 'x' | 'X' | 'o', Some(p)) if text.len() < p => format!("{}{text}", "0".repeat(p - text.len())),
            _ => text,
        };
        pad(&mut out, &text, width, left, zero_pad);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_common_conversions() {
        let mem = Mem::new();
        let mut cpu = Cpu::new(mem);
        mem.write_bytes(0x8000_1000, b"n=%d hex=%08x s=%s f=%.2f c=%c %5u|%-4d|%%\0");
        mem.write_bytes(0x8000_1100, b"text\0");
        cpu.r[1] = 0x8000_2000;
        cpu.r[4] = (-7i32) as u32;
        cpu.r[5] = 0xBEEF;
        cpu.r[6] = 0x8000_1100;
        cpu.f[1].0 = std::f64::consts::PI;
        cpu.r[7] = b'Z' as u32;
        cpu.r[8] = 42;
        cpu.r[9] = 3;
        let mut args = GuestArgs::new(&cpu, 4);
        assert_eq!(
            format(mem, 0x8000_1000, &mut args),
            "n=-7 hex=0000beef s=text f=3.14 c=Z    42|3   |%"
        );
    }

    #[test]
    fn arguments_spill_to_the_stack() {
        let mem = Mem::new();
        let mut cpu = Cpu::new(mem);
        mem.write_bytes(0x8000_1000, b"%d %d %d %d %d %d %d %d %d\0");
        cpu.r[1] = 0x8000_2000;
        for i in 4..=10 {
            cpu.r[i] = i as u32;
        }
        mem.w32(0x8000_2008, 100);
        mem.w32(0x8000_200C, 200);
        let mut args = GuestArgs::new(&cpu, 4);
        assert_eq!(format(mem, 0x8000_1000, &mut args), "4 5 6 7 8 9 10 100 200");
    }
}
