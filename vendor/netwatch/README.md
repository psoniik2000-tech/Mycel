# Netwatch

Mycel carries netwatch 0.19.3 from crates.io (MIT OR Apache-2.0).
In src/interfaces/linux.rs Android reports an unknown default route when
/proc/net/route is inaccessible. Spawning ip in the ARM64 emulator can
deadlock before exec and block opening the database on the next launch.

`netwatch` is a cross-platform library for monitoring of networking interfaces
and route changes.

Used in [iroh](https://github.com/n0-computer/iroh), created with love by the
[n0 team](https://n0.computer/).

# License

This project is licensed under either of

 * Apache License, Version 2.0, ([LICENSE-APACHE](LICENSE-APACHE) or
   http://www.apache.org/licenses/LICENSE-2.0)
 * MIT license ([LICENSE-MIT](LICENSE-MIT) or
   http://opensource.org/licenses/MIT)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in this project by you, as defined in the Apache-2.0 license,
shall be dual licensed as above, without any additional terms or conditions.
