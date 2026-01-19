use clap::Parser;
use core::fmt;
use std::collections::HashMap;
use std::io::Read;
use std::fs;
use std::ops::Range;
use std::path::PathBuf;
use std::ffi::OsStr;

#[derive(Parser, Debug)]
#[command(
    version, 
    about = "Optimizing Brainfuck interpreter.", 
    long_about = None
)]
struct Cli {
    /// Path to the BrainFuck source file
    path: std::path::PathBuf,
    /// Flag to perform transpilation to C
    #[arg(short, long, default_value_t = false, conflicts_with = "profile")]
    transpile: bool,
    /// Flag to disable all optimizations
    #[arg(short = 'O', long, default_value_t = false)]
    nopt: bool,
    /// Flag to enable profiling output
    #[arg(short, long, default_value_t = false)]
    profile: bool,
}

#[derive(Debug, Clone)]
enum BfToken {
    IncrementPointer(u16),
    DecrementPointer(u16),
    IncrementData(u16),
    DecrementData(u16),
    ReadByte,
    WriteByte,
    JumpForward,
    JumpBackward,
    IncrementDataRemote { offset: i32, count: u16 },
    DecrementDataRemote { offset: i32, count: u16 },
    ComputedJumpForward { target: usize },
    ComputedJumpBackward { target: usize },
}

impl fmt::Display for BfToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BfToken::IncrementPointer(n) => write!(f, ">{}", n),
            BfToken::DecrementPointer(n) => write!(f, "<{}", n),
            BfToken::IncrementData(n) => write!(f, "+{}", n),
            BfToken::DecrementData(n) => write!(f, "-{}", n),
            BfToken::ReadByte => write!(f, ","),
            BfToken::WriteByte => write!(f, "."),
            BfToken::JumpForward => write!(f, "["),
            BfToken::JumpBackward => write!(f, "]"),
            BfToken::IncrementDataRemote { offset: _, count: _ } => write!(f, "R"),
            BfToken::DecrementDataRemote { offset: _, count: _ } => write!(f, "r"),
            BfToken::ComputedJumpForward { target: _ } => write!(f, "["),
            BfToken::ComputedJumpBackward { target: _ } => write!(f, "]"),
        }
    }
}

#[derive(Debug)]
struct BfTokenSlice<'a> {
    slice: &'a [BfToken],
}

impl BfTokenSlice<'_> {
    fn from_range(tokens: &[BfToken], range: Range<usize>) -> BfTokenSlice<'_> {
        BfTokenSlice {
            slice: &tokens[range],
        }
    }
}

impl fmt::Display for BfTokenSlice<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for token in self.slice {
            write!(f, "{}", token)?;
        }
        Ok(())
    }
}

impl BfToken {
    fn tokenize(source: &[u8]) -> Vec<BfToken> {
        let mut tokens: Vec<BfToken> = Vec::new();
        let mut chars = source.iter().peekable();

        while let Some(&ch) = chars.peek() {
            match ch {
                b'>' => {
                    let mut count = 0;
                    while let Some(b'>') = chars.peek() {
                        count += 1;
                        chars.next();
                    }
                    tokens.push(BfToken::IncrementPointer(count));
                }
                b'<' => {
                    let mut count = 0;
                    while let Some(b'<') = chars.peek() {
                        count += 1;
                        chars.next();
                    }
                    tokens.push(BfToken::DecrementPointer(count));
                }
                b'+' => {
                    let mut count = 0;
                    while let Some(b'+') = chars.peek() {
                        count += 1;
                        chars.next();
                    }
                    tokens.push(BfToken::IncrementData(count));
                }
                b'-' => {
                    let mut count = 0;
                    while let Some(b'-') = chars.peek() {
                        count += 1;
                        chars.next();
                    }
                    tokens.push(BfToken::DecrementData(count));
                }
                b'.' => {
                    tokens.push(BfToken::WriteByte);
                    chars.next();
                }
                b',' => {
                    tokens.push(BfToken::ReadByte);
                    chars.next();
                }
                b'[' => {
                    tokens.push(BfToken::JumpForward);
                    chars.next();
                }
                b']' => {
                    tokens.push(BfToken::JumpBackward);
                    chars.next();
                }
                _ => {
                    // Ignore any other characters (comments, whitespace, etc.)
                    chars.next();
                }
            }
        }

        tokens
    }

    fn optimize_accesses(tokens: &[BfToken]) -> Vec<BfToken> {
        let mut optimized: Vec<BfToken> = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i..] {
                [BfToken::IncrementPointer(n), BfToken::IncrementData(m), BfToken::DecrementPointer(p), ..] => {
                    optimized.push(BfToken::IncrementDataRemote { offset: *n as i32, count: *m });
                    if n > p {
                        optimized.push(BfToken::IncrementPointer(n - p));
                    }
                    else if n < p {
                        optimized.push(BfToken::DecrementPointer(p - n));
                    }
                    i += 3;
                },
                [BfToken::IncrementPointer(n), BfToken::DecrementData(m), BfToken::DecrementPointer(p), ..] => {
                    optimized.push(BfToken::DecrementDataRemote { offset: *n as i32, count: *m });
                    if n > p {
                        optimized.push(BfToken::IncrementPointer(n - p));
                    }
                    else if n < p {
                        optimized.push(BfToken::DecrementPointer(p - n));
                    }
                    i += 3;
                },
                [BfToken::DecrementPointer(n), BfToken::IncrementData(m), BfToken::IncrementPointer(p), ..] => {
                    optimized.push(BfToken::IncrementDataRemote { offset: 0i32.wrapping_sub(*n as i32), count: *m });
                    if n > p {
                        optimized.push(BfToken::DecrementPointer(n - p));
                    }
                    else if n < p {
                        optimized.push(BfToken::IncrementPointer(p - n));
                    }
                    i += 3;
                },
                [BfToken::DecrementPointer(n), BfToken::DecrementData(m), BfToken::IncrementPointer(p), ..] => {
                    optimized.push(BfToken::DecrementDataRemote { offset: 0i32.wrapping_sub(*n as i32), count: *m });
                    if n > p {
                        optimized.push(BfToken::DecrementPointer(n - p));
                    }
                    else if n < p {
                        optimized.push(BfToken::IncrementPointer(p - n));
                    }
                    i += 3;
                },
                [BfToken::IncrementPointer(n), BfToken::IncrementData(m), BfToken::IncrementPointer(p), ..] => {
                    optimized.push(BfToken::IncrementDataRemote { offset: *n as i32, count: *m });
                    optimized.push(BfToken::IncrementPointer(n + p));
                    i += 3;
                },
                [BfToken::IncrementPointer(n), BfToken::DecrementData(m), BfToken::IncrementPointer(p), ..] => {
                    optimized.push(BfToken::DecrementDataRemote { offset: *n as i32, count: *m });
                    optimized.push(BfToken::IncrementPointer(n + p));
                    i += 3;
                },
                [BfToken::DecrementPointer(n), BfToken::IncrementData(m), BfToken::DecrementPointer(p), ..] => {
                    optimized.push(BfToken::IncrementDataRemote { offset: 0i32.wrapping_sub(*n as i32), count: *m });
                    optimized.push(BfToken::DecrementPointer(n + p));
                    i += 3;
                },
                [BfToken::DecrementPointer(n), BfToken::DecrementData(m), BfToken::DecrementPointer(p), ..] => {
                    optimized.push(BfToken::DecrementDataRemote { offset: 0i32.wrapping_sub(*n as i32), count: *m });
                    optimized.push(BfToken::DecrementPointer(n + p));
                    i += 3;
                },

                _ => {
                    optimized.push(tokens[i].clone());
                    i += 1;
                }
            }

        }

        optimized
    }

    fn optimize_compute_jumps(tokens: &mut [BfToken]) {
        let mut jump_stack: Vec<usize> = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                BfToken::JumpForward => {
                    jump_stack.push(i);                    
                },
                BfToken::JumpBackward => {
                    if let Some(origin) = jump_stack.pop() {
                        tokens[origin] = BfToken::ComputedJumpForward { target: i };
                        tokens[i] = BfToken::ComputedJumpBackward { target: origin };
                    } else {
                        panic!("Unmatched loop end found during optimization.");
                    }
                },
                _ => {},
            }
            i += 1;
        }
    }

    fn transpile(tokens: &[BfToken]) -> String {
        let mut source = String::new();
        source.push_str("// Transpiled BrainFuck to C\n");
        source.push_str("#include <stdio.h>\n");
        source.push_str("unsigned char array[30000] = {0};\n");
        source.push_str("unsigned char *ptr = array;\n");
        source.push_str("int main() {\n");
        
        let mut indent_level = 1;
        let indent = |s: &mut String, level: usize| {
            for _ in 0..level {
                s.push('\t');
            }
        };
        for token in tokens {
            match token {
                BfToken::IncrementPointer(count) => {
                    indent(&mut source, indent_level);
                    source.push_str(&format!("ptr += {};\n", count));
                },
                BfToken::DecrementPointer(count) => {
                    indent(&mut source, indent_level);
                    source.push_str(&format!("ptr -= {};\n", count));
                },
                BfToken::IncrementData(count) => {
                    indent(&mut source, indent_level);
                    source.push_str(&format!("*ptr += {};\n", count));
                },
                BfToken::DecrementData(count) => {
                    indent(&mut source, indent_level);
                    source.push_str(&format!("*ptr -= {};\n", count));
                },
                BfToken::WriteByte => {
                    indent(&mut source, indent_level);
                    source.push_str("putchar(*ptr);\n");
                },
                BfToken::ReadByte => {
                    indent(&mut source, indent_level);
                    source.push_str("*ptr = getchar();\n");
                },
                BfToken::JumpForward => {
                    indent(&mut source, indent_level);
                    source.push_str("while (*ptr) {\n");
                    indent_level += 1;
                },
                BfToken::JumpBackward => {
                    indent_level -= 1;
                    indent(&mut source, indent_level);
                    source.push_str("}\n");
                },
                BfToken::IncrementDataRemote { offset, count } => {
                    indent(&mut source, indent_level);
                    source.push_str(&format!("ptr[{}] += {};\n", offset, count));
                },
                BfToken::DecrementDataRemote { offset, count } => {
                    indent(&mut source, indent_level);
                    source.push_str(&format!("ptr[{}] -= {};\n", offset, count));
                },
                BfToken::ComputedJumpForward { target: _ } => {
                    indent(&mut source, indent_level);
                    source.push_str("while (*ptr) {\n");
                    indent_level += 1;
                },
                BfToken::ComputedJumpBackward { target: _ } => {
                    indent_level -= 1;
                    indent(&mut source, indent_level);
                    source.push_str("}\n");
                },
            }
        }

        source.push_str("\tputchar('\\n');\n");
        source.push_str("    return 0;\n}\n");
        source
    }
}

struct BfVirtualMachine {
    memory: [u8; 30000],
    memory_ptr: usize,
    instruction_ptr: usize,
    stack: Vec<usize>,
}

struct BfProfile {
    instructions: usize,
    ptr_ops: usize,
    data_ops: usize,
    remote_data_ops: usize,
    io_ops: usize,
    jump_fwd_ops: usize,
    jump_bwd_ops: usize,
    loops: Vec<(String, usize)>,
}

impl BfVirtualMachine {
    fn new() -> Self {
        Self {
            memory: [0; 30000],
            memory_ptr: 0,
            instruction_ptr: 0,
            stack: Vec::new(),
        }
    }

    fn interpret_tokenized(&mut self, tokens: &[BfToken]) {
        while self.instruction_ptr < tokens.len() {
            match &tokens[self.instruction_ptr] {
                BfToken::IncrementPointer(count) => self.memory_ptr += *count as usize,
                BfToken::DecrementPointer(count) => self.memory_ptr -= *count as usize,
                BfToken::IncrementData(count) => {
                    self.memory[self.memory_ptr] = self.memory[self.memory_ptr].wrapping_add(*count as u8)
                },
                BfToken::DecrementData(count) => {
                    self.memory[self.memory_ptr] = self.memory[self.memory_ptr].wrapping_sub(*count as u8)
                },
                BfToken::WriteByte => print!("{}", self.memory[self.memory_ptr] as char),
                BfToken::ReadByte => {
                    let mut buffer = [0u8];
                    std::io::stdin().read_exact(&mut buffer).unwrap();
                    self.memory[self.memory_ptr] = buffer[0];
                },
                BfToken::JumpForward => {
                    if self.memory[self.memory_ptr] == 0 {
                        let mut open = 1;
                        while open > 0 {
                            self.instruction_ptr += 1;
                            match &tokens[self.instruction_ptr] {
                                BfToken::JumpForward => open += 1,
                                BfToken::JumpBackward => open -= 1,
                                _ => {}
                            }
                        }
                    } else {
                        self.stack.push(self.instruction_ptr);
                    }
                },
                BfToken::JumpBackward => {
                    if self.memory[self.memory_ptr] != 0 {
                    self.instruction_ptr = *self.stack.last().unwrap();
                    } else {
                        self.stack.pop();
                    }
                },
                BfToken::IncrementDataRemote { offset, count } => {
                    let addr = (self.memory_ptr as i32 + *offset) as usize;
                    self.memory[addr] = self.memory[addr].wrapping_add(*count as u8);
                },
                BfToken::DecrementDataRemote { offset, count } => {
                    let addr = (self.memory_ptr as i32 + *offset) as usize;
                    self.memory[addr] = self.memory[addr].wrapping_sub(*count as u8);
                },
                BfToken::ComputedJumpForward { target } => {
                    if self.memory[self.memory_ptr] == 0 {
                        self.instruction_ptr = *target;
                    } else {
                        self.stack.push(self.instruction_ptr);
                    }
                },
                BfToken::ComputedJumpBackward { target } => {
                    if self.memory[self.memory_ptr] != 0 {
                        self.instruction_ptr = *target;
                    } else {
                        self.stack.pop();
                    }
                },
            }
            self.instruction_ptr += 1;
        }
    }

    fn collect_profile_tokenized(&mut self, tokens: &[BfToken]) -> BfProfile {
        let mut profile = BfProfile {
            instructions: tokens.len(),
            ptr_ops: 0,
            data_ops: 0,
            remote_data_ops: 0,
            io_ops: 0,
            jump_fwd_ops: 0,
            jump_bwd_ops: 0,
            loops: Vec::new(),
        };
        let mut range_loops: HashMap<Range<usize>, usize> = HashMap::new();

        while self.instruction_ptr < tokens.len() {
            match &tokens[self.instruction_ptr] {
                BfToken::IncrementPointer(count) => {
                    self.memory_ptr += *count as usize;
                    profile.ptr_ops += 1;
                }
                BfToken::DecrementPointer(count) => {
                    self.memory_ptr -= *count as usize;
                    profile.ptr_ops += 1;
                },
                BfToken::IncrementData(count) => {
                    self.memory[self.memory_ptr] = self.memory[self.memory_ptr].wrapping_add(*count as u8);
                    profile.data_ops += 1;
                },
                BfToken::DecrementData(count) => {
                    self.memory[self.memory_ptr] = self.memory[self.memory_ptr].wrapping_sub(*count as u8);
                    profile.data_ops += 1;
                },
                BfToken::WriteByte => {
                    print!("{}", self.memory[self.memory_ptr] as char);
                    profile.io_ops += 1;
                },
                BfToken::ReadByte => {
                    let mut buffer = [0u8];
                    std::io::stdin().read_exact(&mut buffer).unwrap();
                    self.memory[self.memory_ptr] = buffer[0];
                    profile.io_ops += 1;
                },
                BfToken::JumpForward => {
                    if self.memory[self.memory_ptr] == 0 {
                        let mut open = 1;
                        while open > 0 {
                            self.instruction_ptr += 1;
                            match &tokens[self.instruction_ptr] {
                                BfToken::JumpForward => open += 1,
                                BfToken::JumpBackward => open -= 1,
                                _ => {}
                            }
                        }
                        profile.jump_fwd_ops += 1;
                    } else {
                        self.stack.push(self.instruction_ptr);
                    }
                },
                BfToken::JumpBackward => {
                    if self.memory[self.memory_ptr] != 0 {
                        self.instruction_ptr = *self.stack.last().unwrap();
                        profile.jump_bwd_ops += 1;
                    } else {
                        self.stack.pop();
                    }
                },
                BfToken::IncrementDataRemote { offset, count } => {
                    let addr = (self.memory_ptr as i32 + *offset) as usize;
                    self.memory[addr] = self.memory[addr].wrapping_add(*count as u8);
                    profile.remote_data_ops += 1;
                },
                BfToken::DecrementDataRemote { offset, count } => {
                    let addr = (self.memory_ptr as i32 + *offset) as usize;
                    self.memory[addr] = self.memory[addr].wrapping_sub(*count as u8);
                    profile.remote_data_ops += 1;
                },
                BfToken::ComputedJumpForward { target } => {
                    if self.memory[self.memory_ptr] == 0 {
                        let key = self.instruction_ptr..*target + 1;
                        self.instruction_ptr = *target;
                        profile.jump_fwd_ops += 1;
                        // let key: (usize, usize) = (self.instruction_ptr, *target);
                        *range_loops.entry(key).or_insert(0) += 1;                
                    } else {
                        self.stack.push(self.instruction_ptr);
                    }
                },
                BfToken::ComputedJumpBackward { target } => {
                    if self.memory[self.memory_ptr] != 0 {
                        let key = *target..self.instruction_ptr + 1;
                        self.instruction_ptr = *target;
                        profile.jump_bwd_ops += 1;
                        *range_loops.entry(key).or_insert(0) += 1;                

                    } else {
                        self.stack.pop();
                    }
                },
            }
            self.instruction_ptr += 1;
        }

        // Collect the loops in a readable format:
        // let mut formatted_loops: HashMap<String, usize> = HashMap::new();
        let to_slice = |key: Range<usize>| -> BfTokenSlice {
            BfTokenSlice::from_range(tokens, key.clone())
        };
        let mut loops_map: HashMap<String, usize> = HashMap::new();
        for (range, count) in range_loops.iter() {
            *loops_map.entry(to_slice(range.clone()).to_string()).or_insert(0) += *count;
        }
        profile.loops = loops_map.into_iter().collect();
        profile.loops.sort_by(|a, b| b.1.cmp(&a.1));

        profile
    }
}

fn main() {
    let args = Cli::parse();
    let source = std::fs::read(&args.path).expect("Failed to read source file.");
    println!("{:?}", args);
    
    if args.transpile {
        let mut tokens = BfToken::tokenize(&source); 
        if !args.nopt {
            tokens = BfToken::optimize_accesses(&tokens);
        }
        let bf_filestem = args.path.file_prefix().unwrap_or(OsStr::new("main"));
        let c_file = PathBuf::from(bf_filestem).with_extension("c");
        let c_code = BfToken::transpile(&tokens);
        fs::write(&c_file, c_code).expect(&format!("Failed to write to C source file: {:?}.", c_file));
    }
    else {
        let mut tokens = BfToken::tokenize(&source);
        if !args.nopt {
            tokens = BfToken::optimize_accesses(&tokens);
            BfToken::optimize_compute_jumps(&mut tokens);
        }
        let start = std::time::Instant::now();
        if args.profile {
            let mut vm = BfVirtualMachine::new();
            let profile = vm.collect_profile_tokenized(&tokens);
            println!("Profile Report:");
            println!("Total Instructions Executed: {}", profile.instructions);
            println!("Pointer Operations: {}", profile.ptr_ops);
            println!("Data Operations: {}", profile.data_ops);
            println!("Remote Data Operations: {}", profile.remote_data_ops);
            println!("I/O Operations: {}", profile.io_ops);
            println!("Jump Forward Operations: {}", profile.jump_fwd_ops);
            println!("Jump Backward Operations: {}", profile.jump_bwd_ops);
            println!("Loop Execution Counts:");
            for (loop_tokens, count) in profile.loops.iter() {
                println!("\tLoop '{}' executed {} times", loop_tokens, count);
            }
        } else {
            BfVirtualMachine::new().interpret_tokenized(&tokens);
            println!("\n{}", BfTokenSlice::from_range(&tokens, 0..tokens.len()));
        }
        let duration = start.elapsed();
        println!("\nExecution time: {:?}", duration);
    }
}

