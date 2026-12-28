# Late fullscreen commit

Run these checks against a release compositor from the repository root.
They require Xvfb, libX11, dbus-run-session and Python 3 on Linux. Override
`XVFB` or `PYTHON` to select a local executable.

```sh
verification/fullscreen/check.sh target/release/cosmic-comp
TEST_FIXED_SIZE=1 verification/fullscreen/check.sh target/release/cosmic-comp
```

The test starts two tiled Wayland clients inside a private Xvfb display.
One requests fullscreen and delays its response beyond the 200 ms motion.
It acknowledges the configure and holds its old buffer for another 200 ms.
A horizontal scanline from the private display measures how much of the
window remains visible. The test checks that the window stays full width
until the client commits and returns to its original tile on exit.

The second case deliberately commits a 960-pixel-wide window so a compositor
that stretches smaller fullscreen buffers permanently will fail. This test
does not exercise physical display planes, hardware scanout or power use.

The neighboring tile records every requested size from fullscreen entry
through exit. A transient expansion fails the test even if the final
dimensions are correct, since terminals may rewrap text for that buffer.
A second fullscreen cycle ends by disconnecting the fullscreen client.
The surviving tile must then expand to fill the work area.
