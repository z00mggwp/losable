# Contributing

- `src/look.rs` decides what is data and what is noise. It has no input or output, so most tests are there.
- `src/docker.rs` asks Docker. It must only ever send `GET` and `HEAD`.
- `src/main.rs` puts both together and prints.

```
cargo test
cargo build --release && python3 tests/real.py target/release/losable
```

The second line starts and deletes containers of a compose project called `shop`, so don't run it where you have one with that name.

An image that shows up although nothing is lost is a good bug report. Please add the image and the path. A new entry for the noise list has to be a path that never holds data of anybody.
