import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Pane {
    property alias title: titleLabel.text
    default property alias actions: actionRow.data

    leftPadding: 16
    rightPadding: 16
    topPadding: 12
    bottomPadding: 4

    RowLayout {
        anchors.fill: parent
        spacing: 8

        Label {
            id: titleLabel
            Layout.fillWidth: true
            font.pixelSize: 18
            font.bold: true
        }
        RowLayout {
            id: actionRow
            spacing: 6
        }
    }
}
