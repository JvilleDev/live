# Agent guide
- Branch `app`: a native Android app (Kotlin, Jetpack Compose) that remote-controls the Windows studio on `main`.
- Build: `./gradlew assembleGithubDebug`; tests: `./gradlew testGithubDebugUnitTest testPlayDebugUnitTest`. No release builds unless asked. The `play` flavor must never update itself.
- The protocol is the desktop app's local server (`git show main:crates/live-mcp/src/tools.rs`).
- No fake data or simulated state in production code.
- The token is stored encrypted and never logged. It only travels in cleartext to 127.0.0.1; over the network it is HTTPS pinned to the certificate seen while pairing.
