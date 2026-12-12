# Скриня: Rust core

The Rust core of Скриня, growing beside the Python code until Python is no longer needed. The plan, the
module boundaries and how both share one archive are in [docs/rust-core.md](../docs/rust-core.md).

| Crate | What it does now |
|---|---|
| `crates/skrynia-labels` | Label rules with no database: name folding for search, membership sources, starting slices. |
| `crates/skrynia-store` | The SQLite archive: open and create, labels and memberships, personal names, search, journal, task queue, results, and the single writer thread that puts the user's writes first. |

## Running the tests

```
cd rust
cargo test
```

SQLite is built in, so nothing else has to be installed. The interop test runs the Python code
(`tools/interop_python.py`) on the same archive when Python 3.10+ is found; set `SKRYNIA_REQUIRE_PYTHON=1`
to make a missing Python an error, or `SKRYNIA_PYTHON` to pick the interpreter.

## When the Python schema changes

```
python rust/tools/python_reference.py          # rewrite rust/schema/ and rust/fixtures/
python rust/tools/python_reference.py --check  # only check
```

Then run `cargo test`: it shows what the Rust core has to follow.
