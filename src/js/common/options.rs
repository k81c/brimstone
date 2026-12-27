use std::{
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use clap::Parser;

use crate::common::{
    constants::{
        DEFAULT_MAX_HEAP_SIZE, DEFAULT_MIN_HEAP_SIZE, GIGABYTE_BYTES, MAX_HEAP_SIZE,
        MEGABYTE_BYTES, MIN_HEAP_SIZE,
    },
    serialized_heap::{SerializedHeap, get_default_serialized_heap},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum JitReadTier {
    Own,
    OwnNull,
    ArrayLength,
    DenseIndex,
    DenseMul,
    DenseMulNot,
    StringOwn,
    StringOwnMulImm,
    MethodNull,
    MethodProto,
    MethodCall,
    MethodBitAnd,
    MethodSmiCompare,
}

fn parse_method_call_site(value: &str) -> Result<(usize, usize), String> {
    let (start, pc) = value.split_once(':').ok_or("expected START:PC")?;
    Ok((
        start.parse().map_err(|_| "invalid source start")?,
        pc.parse().map_err(|_| "invalid bytecode PC")?,
    ))
}

/// Raw command line arguments.
#[derive(Parser)]
#[command(about)]
pub struct Args {
    /// Enable the experimental x86-64 JIT (Windows or Linux).
    #[arg(long, default_value_t = false)]
    pub jit: bool,
    /// Resume native code after a successful named-property store helper when safe.
    #[arg(long, default_value_t = false)]
    pub jit_set_named_property_resume: bool,
    /// Combine the named-property hit and miss helpers into one call.
    #[arg(long, default_value_t = false)]
    pub jit_set_named_property_combined: bool,
    /// Probe polymorphic own data stores in the split named-store path.
    #[arg(long, default_value_t = false)]
    pub jit_polymorphic_own_store: bool,
    /// Increase retry delays after repeated short JIT exits.
    #[arg(long, default_value_t = false)]
    pub jit_adaptive_backoff: bool,
    /// Force a collection at JIT budget safepoints.
    #[arg(long, default_value_t = false)]
    pub jit_gc_stress: bool,
    /// Collect at native budget exits and after a native property helper throws.
    #[arg(long, default_value_t = false)]
    pub jit_direct_gc_stress: bool,
    /// Select an experimental comparison tier for Baseline JIT.
    #[arg(long, value_enum)]
    pub jit_read_tier: Option<JitReadTier>,
    /// Measurement selector: function source start byte and bytecode PC (START:PC).
    #[arg(long, value_parser = parse_method_call_site)]
    pub jit_method_call_site: Option<(usize, usize)>,
    /// Print experimental JIT counters.
    #[arg(long, default_value_t = false)]
    pub jit_stats: bool,
    /// Parse as module instead of script
    #[arg(short, long, default_value_t = false)]
    pub module: bool,

    /// Whether to enable Annex B extensions
    #[arg(long, default_value_t = cfg!(feature = "annex_b"))]
    pub annex_b: bool,

    /// Expose global gc methods
    #[arg(long, default_value_t = false)]
    pub expose_gc: bool,

    /// Expose the test262 object
    #[arg(long, default_value_t = false)]
    pub expose_test_262: bool,

    /// Expose the test shell methods for compatibility with the test shell of other engines
    #[arg(long, default_value_t = false)]
    pub expose_test_shell_compat: bool,

    /// The minimum heap size. Must be between 4MB and 4GB, specified in the form "XMB" or "XGB"
    /// where X is a power of 2.
    #[arg(long, value_parser = parse_min_heap_size_arg)]
    pub min_heap_size: Option<usize>,

    /// The minimum heap size. Must be between 4MB and 4GB, specified in the form "XMB" or "XGB"
    /// where X is a power of 2.
    #[arg(long, value_parser = parse_max_heap_size_arg)]
    pub max_heap_size: Option<usize>,

    /// Do not use colors when printing to terminal. Otherwise use colors if supported.
    #[arg(long, default_value_t = false)]
    pub no_color: bool,

    /// Print statistics about the parse phase
    #[arg(long, default_value_t = false)]
    pub parse_stats: bool,

    /// Print the AST to the console
    #[arg(long, default_value_t = false)]
    pub print_ast: bool,

    /// Print the bytecode for all functions to the console
    #[arg(long, default_value_t = false)]
    pub print_bytecode: bool,

    /// Print the bytecode for all RegExps to the console
    #[arg(long, default_value_t = false)]
    pub print_regexp_bytecode: bool,

    /// Save a Graphviz DOT file of the bytecode for all functions into the given directory.
    /// Defaults to the "dotfiles" directory.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = DEFAULT_DOTFILE_DIRECTORY)]
    pub save_bytecode_dotfiles: Option<String>,

    /// Save a Graphviz DOT file of the bytecode for all RegExps into the given directory. Defaults
    /// to the "dotfiles" directory.
    #[arg(long, num_args = 0..=1, require_equals = true, default_missing_value = DEFAULT_DOTFILE_DIRECTORY)]
    pub save_regexp_bytecode_dotfiles: Option<String>,

    #[arg(required = true)]
    pub files: Vec<String>,

    /// Args after an optional `--`
    #[arg(last = true, hide = true)]
    pub script_args: Vec<String>,
}

/// Captured console output for embedded queries (M2 F6).
///
/// The host installs a shared buffer through `OptionsBuilder::console_buffer`; the engine writes
/// `console.*` lines into it instead of stdout and the host drains it through `Context::drain_console`.
#[derive(Default)]
pub struct ConsoleBuffer {
    /// UTF-8 log bytes captured so far.
    pub bytes: Vec<u8>,
    /// Hard cap on `bytes` (normally 256 KiB).
    pub cap: usize,
    /// Number of bytes that did not fit into the buffer.
    pub truncated: usize,
}

impl ConsoleBuffer {
    pub fn new(cap: usize) -> Self {
        Self { bytes: Vec::new(), cap, truncated: 0 }
    }

    /// Append one formatted line, counting any overflow toward `truncated`.
    pub fn write_line(&mut self, line: &str) {
        let remaining = self.cap.saturating_sub(self.bytes.len());
        // Once the cap is reached, stop writing entirely. Appending a newline per line would let
        // `bytes` grow without bound and make `drain_console` allocate a String per overflow line.
        if remaining == 0 {
            self.truncated = self.truncated.saturating_add(line.len().saturating_add(1));
            return;
        }

        // One byte is reserved for the newline.
        let available = remaining - 1;
        let take = line.len().min(available);
        self.bytes.extend_from_slice(&line.as_bytes()[..take]);
        self.bytes.push(b'\n');
        let skipped = line.len() - take;
        if skipped > 0 {
            self.truncated = self.truncated.saturating_add(skipped);
        }
    }
}

/// Stack and depth limits for one execution (M0 embed API).
///
/// `max_slots` is the total number of VM stack slots allocated when the context is created;
/// `reserve_slots` is kept free so that a `RangeError` can still be constructed on overflow.
#[derive(Clone, Debug)]
pub struct StackConfig {
    /// Total VM stack slots (524,288 slots = 4 MiB on 64-bit).
    pub max_slots: usize,
    /// Slots reserved for error generation.
    pub reserve_slots: usize,
    /// Maximum nested dispatches (Rust -> VM re-entry).
    pub max_dispatch_depth: u32,
    /// Maximum nested native calls (parser / JSON / RegExp / call_from_rust).
    pub max_native_depth: u32,
    /// Maximum number of frames captured in a stack trace.
    pub max_backtrace_frames: u16,
}

impl Default for StackConfig {
    fn default() -> Self {
        Self {
            max_slots: 524_288,
            reserve_slots: 8_192,
            max_dispatch_depth: crate::runtime::bytecode::vm::MAX_DISPATCH_DEPTH as u32,
            max_native_depth: 256,
            max_backtrace_frames: 50,
        }
    }
}

/// Options passed throughout the program.
pub struct Options {
    pub jit_method_call_site: Option<(usize, usize)>,
    pub jit_read_tier: Option<JitReadTier>,
    pub jit: bool,
    pub jit_set_named_property_resume: bool,
    pub jit_set_named_property_combined: bool,
    pub jit_polymorphic_own_store: bool,
    pub jit_adaptive_backoff: bool,
    /// Whether timed trials can stop native code that is slower than the interpreter. Only turned
    /// off by tests that check when native code runs, since the result depends on the machine.
    pub jit_profitability_trials: bool,
    pub jit_gc_stress: bool,
    pub jit_direct_gc_stress: bool,
    pub jit_stats: bool,
    /// Whether Annex B extensions are enabled
    pub annex_b: bool,

    /// Print each AST to the console
    pub print_ast: bool,

    /// Print the bytecode to the console
    pub print_bytecode: bool,

    /// Output directory for Graphviz function bytecode dotfiles, if any.
    pub bytecode_dotfile_directory: Option<PathBuf>,

    /// Print the bytecode for all RegExps to the console
    pub print_regexp_bytecode: bool,

    /// Output directory for Graphviz RegExp bytecode dotfiles, if any.
    pub regexp_dotfile_directory: Option<PathBuf>,

    /// Buffer to write all dumped output into instead of stdout
    pub dump_buffer: Option<Mutex<String>>,

    /// Buffer to write console output into instead of stdout (M2 F6).
    pub console_buffer: Option<Arc<Mutex<ConsoleBuffer>>>,

    /// The minimum heap size in bytes
    pub min_heap_size: usize,

    /// The maximum heap size in bytes
    pub max_heap_size: usize,

    /// Stack and depth limits for this context (M0 embed API)
    pub stack: StackConfig,

    /// Maximum nesting depth accepted by `JSON.parse` (M2 hardening).
    pub max_json_depth: u32,

    /// Maximum RegExp VM instructions executed in one match (M2 hardening).
    pub max_regex_steps: u64,

    /// Whether to use colors when printing to the terminal
    pub no_color: bool,

    /// Print statistics about the parse phase
    pub parse_stats: bool,

    /// Expose the global `gc` object
    pub expose_gc: bool,

    /// Expose the global `$262` object for test262 tests
    pub expose_test_262: bool,

    /// Expose global methods for test shell compatibility
    pub expose_test_shell_compat: bool,

    /// Args passed to the program after `--`
    pub script_args: Vec<String>,

    /// Create the heap from this SerializedHeap if set, otherwise create heap from scratch.
    pub serialized_heap: Option<&'static SerializedHeap<'static>>,
}

impl Options {
    /// Create a new options struct from command line arguments.
    pub fn new_from_args(args: &Args) -> Result<Self, OptionCreationError> {
        OptionsBuilder::new_from_args(args).build()
    }

    pub fn dump_buffer(&self) -> Option<MutexGuard<'_, String>> {
        self.dump_buffer
            .as_ref()
            .map(|buffer| buffer.lock().unwrap())
    }
}

impl Default for Options {
    /// Create a new options struct with default values.
    fn default() -> Self {
        OptionsBuilder::new().build().unwrap()
    }
}

pub struct OptionsBuilder(Options);

impl OptionsBuilder {
    /// Create new options with default values.
    pub fn new() -> Self {
        Self(Options {
            jit_method_call_site: None,
            jit_read_tier: None,
            jit: false,
            jit_set_named_property_resume: false,
            jit_set_named_property_combined: false,
            jit_polymorphic_own_store: false,
            jit_adaptive_backoff: false,
            jit_profitability_trials: true,
            jit_gc_stress: false,
            jit_direct_gc_stress: false,
            jit_stats: false,
            annex_b: cfg!(feature = "annex_b"),
            print_ast: false,
            print_bytecode: false,
            bytecode_dotfile_directory: None,
            print_regexp_bytecode: false,
            regexp_dotfile_directory: None,
            dump_buffer: None,
            console_buffer: None,
            min_heap_size: DEFAULT_MIN_HEAP_SIZE,
            max_heap_size: DEFAULT_MAX_HEAP_SIZE,
            stack: StackConfig::default(),
            max_json_depth: 1024,
            max_regex_steps: 10_000_000,
            no_color: false,
            parse_stats: false,
            expose_gc: false,
            expose_test_262: false,
            expose_test_shell_compat: false,
            script_args: vec![],
            serialized_heap: get_default_serialized_heap(),
        })
    }

    /// Create new options from command line arguments.
    pub fn new_from_args(args: &Args) -> Self {
        let bytecode_dotfile_directory = args.save_bytecode_dotfiles.as_ref().map(PathBuf::from);
        let regexp_dotfile_directory = args
            .save_regexp_bytecode_dotfiles
            .as_ref()
            .map(PathBuf::from);

        OptionsBuilder::new()
            .jit(args.jit)
            .jit_read_tier(args.jit_read_tier)
            .jit_method_call_site(args.jit_method_call_site)
            .jit_set_named_property_resume(args.jit_set_named_property_resume)
            .jit_set_named_property_combined(args.jit_set_named_property_combined)
            .jit_polymorphic_own_store(args.jit_polymorphic_own_store)
            .jit_adaptive_backoff(args.jit_adaptive_backoff)
            .jit_gc_stress(args.jit_gc_stress)
            .jit_direct_gc_stress(args.jit_direct_gc_stress)
            .jit_stats(args.jit_stats)
            .annex_b(args.annex_b)
            .print_ast(args.print_ast)
            .print_bytecode(args.print_bytecode)
            .bytecode_dotfile_directory(bytecode_dotfile_directory)
            .print_regexp_bytecode(args.print_regexp_bytecode)
            .regexp_dotfile_directory(regexp_dotfile_directory)
            .min_heap_size(args.min_heap_size.unwrap_or(DEFAULT_MIN_HEAP_SIZE))
            .max_heap_size(args.max_heap_size.unwrap_or(DEFAULT_MAX_HEAP_SIZE))
            .no_color(args.no_color)
            .parse_stats(args.parse_stats)
            .expose_gc(args.expose_gc)
            .expose_test_262(args.expose_test_262)
            .expose_test_shell_compat(args.expose_test_shell_compat)
            .script_args(args.script_args.clone())
    }

    /// Return the options that have been built, consuming the builder.
    pub fn build(self) -> Result<Options, OptionCreationError> {
        self.validate()?;

        Ok(self.0)
    }

    fn validate(&self) -> Result<(), OptionCreationError> {
        if self.0.jit
            && !cfg!(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))
        {
            return Err(OptionCreationError::new("JIT requires x86-64 Windows or Linux".into()));
        }
        if (self.0.jit_read_tier.is_some()
            || self.0.jit_adaptive_backoff
            || self.0.jit_gc_stress
            || self.0.jit_direct_gc_stress
            || self.0.jit_stats
            || self.0.jit_set_named_property_resume
            || self.0.jit_set_named_property_combined
            || self.0.jit_polymorphic_own_store)
            && !self.0.jit
        {
            return Err(OptionCreationError::new("JIT options require --jit".into()));
        }
        if self.0.jit_method_call_site.is_some()
            && !matches!(
                self.0.jit_read_tier,
                Some(
                    JitReadTier::MethodCall
                        | JitReadTier::MethodBitAnd
                        | JitReadTier::MethodSmiCompare
                )
            )
        {
            return Err(OptionCreationError::new(
                "--jit-method-call-site requires a method-call, method-bit-and, or method-smi-compare tier".into(),
            ));
        }
        if self.0.jit_set_named_property_combined && !self.0.jit_set_named_property_resume {
            return Err(OptionCreationError::new(
                "--jit-set-named-property-combined requires --jit-set-named-property-resume".into(),
            ));
        }
        if self.0.jit_polymorphic_own_store && !self.0.jit_set_named_property_resume {
            return Err(OptionCreationError::new(
                "--jit-polymorphic-own-store requires --jit-set-named-property-resume".into(),
            ));
        }
        if self.0.jit_polymorphic_own_store && self.0.jit_set_named_property_combined {
            return Err(OptionCreationError::new(
                "--jit-polymorphic-own-store does not support --jit-set-named-property-combined"
                    .into(),
            ));
        }
        if self.0.jit_gc_stress && self.0.jit_direct_gc_stress {
            return Err(OptionCreationError::new(
                "JIT GC stress modes are mutually exclusive".into(),
            ));
        }
        validate_max_heap_size_arg(self.0.max_heap_size).map_err(OptionCreationError::new)?;
        validate_min_heap_size_arg(self.0.min_heap_size).map_err(OptionCreationError::new)?;

        if self.0.min_heap_size > self.0.max_heap_size {
            return Err(OptionCreationError::new(format!(
                "Min heap size ({}) cannot be greater than max heap size ({})",
                format_byte_size(self.0.min_heap_size),
                format_byte_size(self.0.max_heap_size)
            )));
        }

        let stack = &self.0.stack;
        if stack.max_slots <= stack.reserve_slots + 1024 {
            return Err(OptionCreationError::new(
                "Stack max_slots must leave at least 1024 slots beyond reserve_slots".to_string(),
            ));
        }
        if stack.max_dispatch_depth == 0 || stack.max_native_depth == 0 {
            return Err(OptionCreationError::new(
                "Stack depth limits must be non-zero".to_string(),
            ));
        }
        if stack.max_backtrace_frames == 0 {
            return Err(OptionCreationError::new(
                "max_backtrace_frames must be non-zero".to_string(),
            ));
        }
        if self.0.max_json_depth == 0 || self.0.max_regex_steps == 0 {
            return Err(OptionCreationError::new(
                "JSON depth and RegExp step budgets must be non-zero".to_string(),
            ));
        }

        Ok(())
    }

    pub fn annex_b(mut self, annex_b: bool) -> Self {
        self.0.annex_b = annex_b;
        self
    }

    pub fn jit_method_call_site(mut self, site: Option<(usize, usize)>) -> Self {
        self.0.jit_method_call_site = site;
        self
    }

    pub fn jit_read_tier(mut self, tier: Option<JitReadTier>) -> Self {
        self.0.jit_read_tier = tier;
        self
    }

    pub fn jit(mut self, enabled: bool) -> Self {
        self.0.jit = enabled;
        self
    }
    pub fn jit_set_named_property_resume(mut self, enabled: bool) -> Self {
        self.0.jit_set_named_property_resume = enabled;
        self
    }
    pub fn jit_set_named_property_combined(mut self, enabled: bool) -> Self {
        self.0.jit_set_named_property_combined = enabled;
        self
    }
    pub fn jit_polymorphic_own_store(mut self, enabled: bool) -> Self {
        self.0.jit_polymorphic_own_store = enabled;
        self
    }
    pub fn jit_adaptive_backoff(mut self, enabled: bool) -> Self {
        self.0.jit_adaptive_backoff = enabled;
        self
    }
    pub fn jit_profitability_trials(mut self, enabled: bool) -> Self {
        self.0.jit_profitability_trials = enabled;
        self
    }
    pub fn jit_gc_stress(mut self, enabled: bool) -> Self {
        self.0.jit_gc_stress = enabled;
        self
    }
    pub fn jit_direct_gc_stress(mut self, enabled: bool) -> Self {
        self.0.jit_direct_gc_stress = enabled;
        self
    }
    pub fn jit_stats(mut self, enabled: bool) -> Self {
        self.0.jit_stats = enabled;
        self
    }

    pub fn print_ast(mut self, print_ast: bool) -> Self {
        self.0.print_ast = print_ast;
        self
    }

    pub fn print_bytecode(mut self, print_bytecode: bool) -> Self {
        self.0.print_bytecode = print_bytecode;
        self
    }

    pub fn bytecode_dotfile_directory(mut self, directory: Option<PathBuf>) -> Self {
        self.0.bytecode_dotfile_directory = directory;
        self
    }

    pub fn print_regexp_bytecode(mut self, print_regexp_bytecode: bool) -> Self {
        self.0.print_regexp_bytecode = print_regexp_bytecode;
        self
    }

    pub fn regexp_dotfile_directory(mut self, directory: Option<PathBuf>) -> Self {
        self.0.regexp_dotfile_directory = directory;
        self
    }

    pub fn min_heap_size(mut self, min_heap_size: usize) -> Self {
        self.0.min_heap_size = min_heap_size;
        self
    }

    pub fn max_heap_size(mut self, max_heap_size: usize) -> Self {
        self.0.max_heap_size = max_heap_size;
        self
    }

    /// Set the VM stack and depth limits.
    pub fn stack_config(mut self, stack: StackConfig) -> Self {
        self.0.stack = stack;
        self
    }

    /// Maximum nesting depth for `JSON.parse`.
    pub fn max_json_depth(mut self, depth: u32) -> Self {
        self.0.max_json_depth = depth;
        self
    }

    /// Maximum number of RegExp VM instructions per match.
    pub fn max_regex_steps(mut self, steps: u64) -> Self {
        self.0.max_regex_steps = steps;
        self
    }

    /// Recommended defaults for short-lived embedded queries: 8 MiB / 128 MiB heap and the
    /// standard `StackConfig`. The upstream CLI defaults are left unchanged.
    pub fn for_embedding(self) -> Self {
        self.min_heap_size(8 * MEGABYTE_BYTES)
            .max_heap_size(128 * MEGABYTE_BYTES)
            .stack_config(StackConfig::default())
    }

    pub fn dump_buffer(mut self, dump_buffer: Option<Mutex<String>>) -> Self {
        self.0.dump_buffer = dump_buffer;
        self
    }

    /// Install a shared console capture buffer for embedded queries.
    pub fn console_buffer(mut self, buffer: Option<Arc<Mutex<ConsoleBuffer>>>) -> Self {
        self.0.console_buffer = buffer;
        self
    }

    pub fn no_color(mut self, no_color: bool) -> Self {
        self.0.no_color = no_color;
        self
    }

    pub fn parse_stats(mut self, parse_stats: bool) -> Self {
        self.0.parse_stats = parse_stats;
        self
    }

    pub fn expose_gc(mut self, expose_gc: bool) -> Self {
        self.0.expose_gc = expose_gc;
        self
    }

    pub fn expose_test_262(mut self, expose_test_262: bool) -> Self {
        self.0.expose_test_262 = expose_test_262;
        self
    }

    pub fn expose_test_shell_compat(mut self, expose_test_shell_compat: bool) -> Self {
        self.0.expose_test_shell_compat = expose_test_shell_compat;
        self
    }

    pub fn script_args(mut self, script_args: Vec<String>) -> Self {
        self.0.script_args = script_args;
        self
    }

    pub fn serialized_heap(
        mut self,
        serialized_heap: Option<&'static SerializedHeap<'static>>,
    ) -> Self {
        self.0.serialized_heap = serialized_heap;
        self
    }
}

const DEFAULT_DOTFILE_DIRECTORY: &str = "dotfiles";

fn parse_min_heap_size_arg(size_arg: &str) -> Result<usize, String> {
    let size = parse_heap_size_arg(size_arg)
        .map_err(|_| "Min heap size must be specified in the form XMB or XGB".to_string())?;

    validate_min_heap_size_arg(size)?;

    Ok(size)
}

fn validate_min_heap_size_arg(size: usize) -> Result<(), String> {
    if size < MIN_HEAP_SIZE {
        return Err(format!("Min heap size must be at least {}", format_byte_size(MIN_HEAP_SIZE)));
    }

    if !size.is_power_of_two() {
        return Err("Min heap size must be a power of 2".to_string());
    }

    Ok(())
}

fn parse_max_heap_size_arg(size_arg: &str) -> Result<usize, String> {
    let size = parse_heap_size_arg(size_arg)
        .map_err(|_| "Max heap size must be specified in the form XMB or XGB".to_string())?;

    validate_max_heap_size_arg(size)?;

    Ok(size)
}

fn validate_max_heap_size_arg(size: usize) -> Result<(), String> {
    if size > MAX_HEAP_SIZE {
        return Err(format!("Max heap size must be at most {}", format_byte_size(MAX_HEAP_SIZE)));
    }

    if !size.is_power_of_two() {
        return Err("Max heap size must be a power of 2".to_string());
    }

    Ok(())
}

/// Parse a heap size argument in the form "XMB" or "XGB".
fn parse_heap_size_arg(size_arg: &str) -> Result<usize, ()> {
    if size_arg.ends_with("MB") {
        let size = parse_heap_size_number(size_arg)?;
        Ok(size * MEGABYTE_BYTES)
    } else if size_arg.ends_with("GB") {
        let size = parse_heap_size_number(size_arg)?;
        Ok(size * GIGABYTE_BYTES)
    } else {
        Err(())
    }
}

fn parse_heap_size_number(size_arg: &str) -> Result<usize, ()> {
    let size_no_suffix = &size_arg[..size_arg.len() - 2];
    if let Ok(size) = size_no_suffix.parse::<usize>() {
        Ok(size)
    } else {
        Err(())
    }
}

/// Format a byte size as "XMB", "XGB", or "XB".
fn format_byte_size(size: usize) -> String {
    if size.is_multiple_of(GIGABYTE_BYTES) {
        format!("{}GB", size / GIGABYTE_BYTES)
    } else if size.is_multiple_of(MEGABYTE_BYTES) {
        format!("{}MB", size / MEGABYTE_BYTES)
    } else {
        format!("{size}B")
    }
}

#[derive(Debug)]
pub struct OptionCreationError(String);

impl OptionCreationError {
    pub fn new(message: String) -> Self {
        Self(message)
    }
}

impl fmt::Display for OptionCreationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<&str> for OptionCreationError {
    fn from(value: &str) -> Self {
        Self(value.to_string())
    }
}
