import QtQuick
import QtTest
import WinBridge

// Run by tests/run.sh with WINBRIDGE_BIN=tests/fake/winbridge (not named tst_*: the main run must not pick it up).
TestCase {
    name: "FakeCli"

    // A UTF-8 sequence split across two stderr chunks must decode to the character, not U+FFFD.
    function test_split_utf8_stderr() {
        const chunks = []
        let err = null
        Backend.call(["anything"], (code, out, e) => err = e, chunk => chunks.push(chunk))
        tryVerify(() => err !== null, 5000)
        compare(chunks.join(""), "ä\n")
        compare(err, "ä\n")
    }
}
