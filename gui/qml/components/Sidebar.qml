import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Rectangle {
    id: root

    property alias currentIndex: list.currentIndex

    color: palette.base

    Rectangle {
        anchors.right: parent.right
        width: 1
        height: parent.height
        color: palette.mid
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.rightMargin: 1
        spacing: 0

        Label {
            Layout.margins: 16
            text: qsTr("WinBridge")
            font.pixelSize: 20
            font.bold: true
        }

        ListView {
            id: list
            objectName: "pageList"

            Layout.fillWidth: true
            Layout.fillHeight: true
            focus: true
            activeFocusOnTab: true
            keyNavigationEnabled: true
            model: [qsTr("Applications"), qsTr("Inspect"), qsTr("Runtimes"), qsTr("Profiles"), qsTr("Logs"), qsTr("System"), qsTr("Settings")]
            delegate: ItemDelegate {
                required property string modelData
                required property int index

                width: ListView.view.width
                leftPadding: 16
                text: modelData
                highlighted: ListView.isCurrentItem
                onClicked: list.currentIndex = index
            }
        }
    }
}
