// Builds crates/android-relay for Android and puts it where PeekWire takes it
// from. Needed only after a change of it: the result is part of the repository,
// because not every computer that builds PeekWire can build for Android.
//
//   node scripts/android-relay.mjs
//
// It needs Linux with an Intel or AMD processor, or WSL on Windows. A static
// program for Linux runs on Android, too.
import { spawnSync } from "node:child_process";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const target = "x86_64-unknown-linux-gnu";
const script = `
set -e
export CARGO_TARGET_DIR="$HOME/.cache/peekwire-relay"
export RUSTFLAGS="-C target-feature=+crt-static --remap-path-prefix=$HOME=/build"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_LTO=true CARGO_PROFILE_RELEASE_PANIC=abort
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=true
cargo build --release --locked -p peekwire-android-relay --target ${target}
install -m 644 "$CARGO_TARGET_DIR/${target}/release/peekwire-android-relay" crates/platform/src/launch/android-relay-x86_64
`;
const [program, args] = process.platform === "win32" ? ["wsl.exe", ["--", "bash", "-ls"]] : ["bash", ["-s"]];
const { status } = spawnSync(program, args, {
  cwd: root,
  input: script,
  stdio: ["pipe", "inherit", "inherit"],
});
process.exit(status ?? 1);
