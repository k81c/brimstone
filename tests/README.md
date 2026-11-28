# Tests

Brimstone uses a variety of testing strategies all located in this directory.

# Snapshot Tests

A simple, generic snapshot test runner is found in the `snapshot` directory. This runner is used to run the following snapshot test suites:

All snapshot tests are run with `cargo test`. The `error` and `bytecode` suites are currently failing on `master` (pre-existing failures).

- `bytecode` contains snapshot tests for bytecode generation.
- `error` contains snapshot tests for error messages.
- `parser` contains snapshot tests for the parser.
- `regexp_bytecode` contains snapshot tests for regexp bytecode generation.

# Integration Tests

Brimstone has a generic integration test runner which can be used to run multiple suites of tests. This includes both first and third party test suites, such as the official test262 test suite.

The integration test runner is located in the `harness` directory.

## Test Suites

- `integration` contains first party integration tests.
- `test262` contains the third party official test262 tests.

## Installation

The test runner requires the https://github.com/tc39/test262 repo. For consistency the test runner uses the test262 repo pinned to a specific commit. The current commit is defined in `install_test262.sh`.

Install the test262 repo at the pinned commit by running the following script:

```
./tests/test262/install_test262.sh
```

## Running the tests

The test runner is run with `cargo brimstone-test` anywhere in the `brimstone` workspace. Run `cargo brimstone-test -- --help` to see the full set of options for the test runner.

Before running any tests, the test runner must first create an index of all test suites for fast consumption later on. This only needs to be run when the set of tests has changed, e.g. after you add new tests or pull in a new version of the test262 repo. Pass the `--reindex` option to reindex and then immediately run the specified tests.

The integration test suites can be run with:

```
# Run all integration test suites
cargo brimstone-test

# Reindex all tests then run the specified tests
cargo brimstone-test -- --reindex

# Run only the tests that match a filter string
cargo brimstone-test -- language/expressions
```

Other important options include:
- `-s, --suite` specify the test suite to run, e.g. `integration` or `test262`
- `--ignore-unimplemented` ignore tests for features that are not yet implemented
- `--report-test262-progress` report the overall progress against the test262 suite, properly categorizing ignored tests
- `-t, --threads` specify the number of threads to use for running tests, defaults to 8
- `--save-result-files` saves files listing all successful and failed tests
- `--save-time-file` saves a file with the time taken to run each test

## Ignored Tests

The file `ignored_tests.jsonc` for each test suite contains sets of tests which should be ignored by the test runner. These sets of tests are specified by regexp patterns and by feature.

- `known_failures`, which count against test262 progress
- `unimplemented` features, which count against test262 progress
- `non_standard` tests, which do not count against test262 progress
- `slow` tests which are skipped by default
- `gc_stress_test`, which are slow tests that are skipped by default in GC stress test mode

## Manifest

Integration test suites are defined in the root `test_manifest.jsonc` file. This allows configuring the name, paths, and other options for each test suite. The test runner will automatically discover the `brimstone` repo's test manifest if run within the `brimstone` workspace. The path to the test manifest can be specified with the `--test-manifest-path` option.

# Fuzz Tests

Brimstone supports fuzz testing with [googleprojectzero/fuzzilli](https://github.com/googleprojectzero/fuzzilli). Brimstone support for fuzzilli is added in [this fork](https://github.com/Hans-Halverson/fuzzilli-brimstone). A custom harness for Brimstone is included in the `fuzz` directory to integrate with fuzzilli.

The fuzzer can be built and run with:

```
./tests/fuzz/run.sh
```

# Other Rust Tests

Other unit, integration, etc tests written in rust are in the `rust` directory. These are run by `cargo test`.

# Miri

Miri checks the unsafe code for undefined behavior. It needs nightly Rust, so use the wrapper:

```
./tools/miri.sh -- rust::parser   # fast subset, run in CI
./tools/miri.sh -- rust::         # all 19 Rust tests (parser + embed; embed is blocked)
```

Only the `tests` package is a Miri target (`-p brimstone_tests --test tests`). The integration
harness (`threadpool`), the perf harness (`std::process::Command`), and the fuzzer (libFuzzer FFI)
are not interpreted.

Always pass a test-name filter: running the whole test binary under Miri includes the two pre-existing snapshot failures and hides the Miri result. The `miri` CI job currently runs only `rust::parser` and is allowed to fail while it stabilizes. The nightly is pinned in both `tools/miri.sh` and `.github/workflows/ci.yml`; update both together.

## Scope

- `rust::parser` — six parser tests. No garbage collector is involved. Green today.
- `rust::embed` — thirteen embed tests that build a full `Context`. Blocked; see below.
- `snapshot::*` — needs `-Zmiri-disable-isolation` because the runner reads directories, files,
  and the `RECORD` environment variable.

## Known blockers

| Blocker | Location | Status |
| --- | --- | --- |
| Heap is allocated with 4 GiB alignment; Miri's maximum is 2^29 | `src/js/runtime/gc/heap.rs:57,68` with `src/js/common/constants.rs:17` | Needs `cfg(miri)` heap size cap |
| `HandleContext::init` reads uninitialized memory via `mem::replace` | `src/js/runtime/gc/handle.rs:327` | UB; replace with `ptr::write` |
| Handle block aliasing violates Stacked Borrows | `src/js/runtime/gc/handle.rs:273-274` | Clears under `-Zmiri-tree-borrows` |
| `HandleContents = usize` loses provenance on typed load | `src/js/runtime/gc/handle.rs:16`, `src/js/runtime/gc/pointer.rs:48-54` | Needs pointer-typed handle slots |
| Tree Borrows violation in `HandleScope::exit_non_consuming` | `src/js/runtime/gc/handle.rs:165` | Unresolved |

## Flags

- `MIRIFLAGS` in `.cargo/config.toml` supplies the default; an exported `MIRIFLAGS` wins.
- `-Zmiri-tree-borrows` is required for anything that touches the handle blocks.
- `-Zmiri-permissive-provenance` silences integer-to-pointer warnings. The engine stores heap
  pointers as integers in `Value` and in handle slots, so these warnings are expected.
- `-Zmiri-strict-provenance` cannot be used until `Value` stops packing pointers into `u64`.
