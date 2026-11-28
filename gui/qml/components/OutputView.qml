import QtQuick
import QtQuick.Controls

// Read-only monospace text with scrolling (command output, logs).
ScrollView {
    property alias text: area.text

    function append(chunk) {
        area.insert(area.length, chunk)
        area.cursorPosition = area.length
    }

    TextArea {
        id: area
        readOnly: true
        wrapMode: TextEdit.Wrap
        font.family: "monospace"
        selectByMouse: true
    }
}
