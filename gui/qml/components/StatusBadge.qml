import QtQuick
import QtQuick.Controls.Basic

// Colored level tag: ok / warn / fail / info / missing ...
Label {
    property string level

    property color tone: level === "ok" || level === "builtin" || level === "app-dir" || level === "prefix" ? "#27ae60"
                                  : level === "warn" || level === "api-set" ? "#d68910"
                                  : level === "fail" || level === "missing" ? "#c0392b"
                                  : "#7f8c8d"

    text: level.toUpperCase()
    color: "white"
    font.pixelSize: 11
    font.bold: true
    leftPadding: 6
    rightPadding: 6
    topPadding: 2
    bottomPadding: 2
    background: Rectangle {
        radius: 3
        color: parent.tone
    }
    Accessible.name: level
}
