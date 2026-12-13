// The Jantar login screen for SDDM: the "Amber dusk" gradient (or a picture), a clock,
// and a light card with the users, the password, the session and the power buttons.
// Written for both Qt 5 and Qt 6 greeters: no effects modules, only QtQuick and Controls.
import QtQuick 2.15
import QtQuick.Controls 2.15
import QtQuick.Layouts 1.15
import SddmComponents 2.0 as Sddm

Rectangle {
    id: root
    width: 1280
    height: 720
    color: "#1f1a2e"

    readonly property color accent: config.accent || "#1f6fc4"
    readonly property color card: config.card || "#f2f2f0"
    readonly property color ink: config.text || "#222222"
    readonly property real dim: config.dim === undefined || config.dim === "" ? 0.25 : Number(config.dim)
    // Only one screen gets the login; the others show the background.
    readonly property bool primary: typeof primaryScreen === "undefined" ? true : primaryScreen
    readonly property bool listUsers: userModel.count > 0 && userModel.count <= 8
    property int userIndex: userModel.lastIndex >= 0 ? userModel.lastIndex : 0
    property string userName: ""
    property string message: ""

    Sddm.TextConstants { id: textConstants }

    // The background: the gradient drawn on a turned square larger than the screen
    // (160 degrees, like the wallpaper), or the picture from theme.conf.
    Item {
        anchors.fill: parent
        clip: true
        Rectangle {
            readonly property real side: Math.sqrt(root.width * root.width + root.height * root.height)
            width: side
            height: side
            anchors.centerIn: parent
            rotation: -20
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#1f1a2e" }
                GradientStop { position: 0.35; color: "#5a2a3c" }
                GradientStop { position: 0.7; color: "#c0622f" }
                GradientStop { position: 1.0; color: "#f2b25c" }
            }
        }
        Image {
            anchors.fill: parent
            source: config.background || ""
            visible: status === Image.Ready
            fillMode: Image.PreserveAspectCrop
            asynchronous: true
        }
        Rectangle {
            anchors.fill: parent
            color: "black"
            opacity: Math.max(0, Math.min(1, root.dim))
        }
    }

    // The clock and the date.
    Column {
        visible: root.primary
        anchors.horizontalCenter: parent.horizontalCenter
        y: Math.max(24, cardBox.y / 2 - height / 2)
        spacing: 2
        Text {
            id: clock
            anchors.horizontalCenter: parent.horizontalCenter
            color: "white"
            font.pixelSize: Math.round(root.height * 0.1)
            font.weight: Font.Light
            text: root.now(new Date())
        }
        Text {
            id: date
            anchors.horizontalCenter: parent.horizontalCenter
            color: "white"
            opacity: 0.9
            font.pixelSize: Math.max(14, Math.round(root.height * 0.024))
            text: Qt.formatDate(new Date(), Qt.locale().dateFormat(Locale.LongFormat))
        }
    }
    Timer {
        interval: 1000
        running: root.primary
        repeat: true
        onTriggered: {
            var d = new Date()
            clock.text = root.now(d)
            date.text = Qt.formatDate(d, Qt.locale().dateFormat(Locale.LongFormat))
        }
    }

    function now(d) {
        return config.clockFormat ? Qt.formatTime(d, config.clockFormat)
                                  : Qt.formatTime(d, Qt.locale().timeFormat(Locale.ShortFormat).replace(/:ss/, ""))
    }

    function chosenUser() {
        return root.listUsers ? root.userName : nameField.text
    }

    function login() {
        if (root.chosenUser() === "")
            return
        root.message = ""
        sddm.login(root.chosenUser(), password.text, session.currentIndex)
    }

    Connections {
        target: sddm
        function onLoginFailed() {
            root.message = textConstants.loginFailed
            password.text = ""
            password.forceActiveFocus()
            shake.start()
        }
        function onInformationMessage(text) {
            root.message = text
        }
    }

    // The card.
    Rectangle {
        id: cardBox
        visible: root.primary
        width: Math.min(420, root.width - 48)
        height: form.implicitHeight + 56
        anchors.centerIn: parent
        anchors.verticalCenterOffset: root.height * 0.06
        radius: 14
        color: root.card
        opacity: 0.96

        SequentialAnimation {
            id: shake
            loops: 2
            NumberAnimation { target: cardBox; property: "anchors.horizontalCenterOffset"; to: -10; duration: 50 }
            NumberAnimation { target: cardBox; property: "anchors.horizontalCenterOffset"; to: 10; duration: 80 }
            NumberAnimation { target: cardBox; property: "anchors.horizontalCenterOffset"; to: 0; duration: 50 }
        }

        ColumnLayout {
            id: form
            anchors.fill: parent
            anchors.margins: 28
            spacing: 14

            // The users: round avatars (the picture or the first letter); a name field
            // when there are none to list or too many.
            Row {
                visible: root.listUsers
                Layout.alignment: Qt.AlignHCenter
                spacing: 14
                Repeater {
                    model: userModel
                    delegate: Item {
                        width: 72
                        height: 96
                        readonly property bool chosen: index === root.userIndex
                        Component.onCompleted: if (chosen) root.userName = model.name
                        onChosenChanged: if (chosen) root.userName = model.name
                        Rectangle {
                            id: ring
                            width: 64
                            height: 64
                            radius: 32
                            anchors.horizontalCenter: parent.horizontalCenter
                            color: parent.chosen ? root.accent : Qt.darker(root.card, 1.12)
                            Rectangle {
                                anchors.centerIn: parent
                                width: 58
                                height: 58
                                radius: 29
                                color: Qt.darker(root.card, 1.05)
                                clip: true
                                Text {
                                    anchors.centerIn: parent
                                    visible: face.status !== Image.Ready
                                    text: (model.realName || model.name).charAt(0).toUpperCase()
                                    color: root.ink
                                    font.pixelSize: 26
                                }
                                Image {
                                    id: face
                                    anchors.fill: parent
                                    source: model.icon || ""
                                    fillMode: Image.PreserveAspectCrop
                                    visible: status === Image.Ready
                                }
                            }
                        }
                        Text {
                            anchors.top: ring.bottom
                            anchors.topMargin: 6
                            anchors.horizontalCenter: parent.horizontalCenter
                            width: parent.width + 10
                            horizontalAlignment: Text.AlignHCenter
                            elide: Text.ElideRight
                            text: model.realName || model.name
                            color: root.ink
                            font.bold: parent.chosen
                            font.pixelSize: 13
                        }
                        MouseArea {
                            anchors.fill: parent
                            onClicked: {
                                root.userIndex = index
                                password.forceActiveFocus()
                            }
                        }
                    }
                }
            }

            TextField {
                id: nameField
                visible: !root.listUsers
                Layout.fillWidth: true
                placeholderText: textConstants.userName
                text: userModel.lastUser || ""
                color: root.ink
                font.pixelSize: 15
                background: Rectangle {
                    implicitHeight: 40
                    radius: 8
                    color: "white"
                    border.width: nameField.activeFocus ? 2 : 1
                    border.color: nameField.activeFocus ? root.accent : Qt.darker(root.card, 1.25)
                }
                Keys.onReturnPressed: password.forceActiveFocus()
            }

            TextField {
                id: password
                Layout.fillWidth: true
                echoMode: TextInput.Password
                placeholderText: textConstants.password
                color: root.ink
                font.pixelSize: 15
                focus: true
                background: Rectangle {
                    implicitHeight: 40
                    radius: 8
                    color: "white"
                    border.width: password.activeFocus ? 2 : 1
                    border.color: password.activeFocus ? root.accent : Qt.darker(root.card, 1.25)
                }
                Keys.onReturnPressed: root.login()
                Keys.onEnterPressed: root.login()
            }

            Text {
                Layout.fillWidth: true
                visible: text !== ""
                text: root.message !== "" ? root.message
                      : (keyboard.capsLock ? textConstants.capslockWarning : "")
                color: root.message !== "" ? "#b3261e" : root.ink
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                font.pixelSize: 13
            }

            Button {
                id: go
                Layout.fillWidth: true
                text: textConstants.login
                onClicked: root.login()
                contentItem: Text {
                    text: go.text
                    color: "white"
                    font.pixelSize: 15
                    font.bold: true
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                }
                background: Rectangle {
                    implicitHeight: 40
                    radius: 8
                    color: go.down ? Qt.darker(root.accent, 1.2)
                                   : go.hovered ? Qt.lighter(root.accent, 1.1) : root.accent
                }
            }

            // The session to start.
            RowLayout {
                Layout.fillWidth: true
                spacing: 10
                Text {
                    text: textConstants.session
                    color: root.ink
                    opacity: 0.75
                    font.pixelSize: 13
                }
                ComboBox {
                    id: session
                    Layout.fillWidth: true
                    model: sessionModel
                    textRole: "name"
                    currentIndex: sessionModel.lastIndex >= 0 ? sessionModel.lastIndex : 0
                    font.pixelSize: 13
                    contentItem: Text {
                        leftPadding: 10
                        rightPadding: session.indicator.width + 6
                        text: session.displayText
                        color: root.ink
                        font: session.font
                        elide: Text.ElideRight
                        verticalAlignment: Text.AlignVCenter
                    }
                    background: Rectangle {
                        implicitHeight: 34
                        radius: 8
                        color: "white"
                        border.width: session.activeFocus ? 2 : 1
                        border.color: session.activeFocus ? root.accent : Qt.darker(root.card, 1.25)
                    }
                }
            }
        }
    }

    // The machine's name, top left; the power buttons, bottom right.
    Text {
        visible: root.primary
        anchors.left: parent.left
        anchors.top: parent.top
        anchors.margins: 18
        text: sddm.hostName
        color: "white"
        opacity: 0.85
        font.pixelSize: 14
    }

    Row {
        visible: root.primary
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        anchors.margins: 18
        spacing: 10
        Repeater {
            model: [
                { label: textConstants.suspend, can: sddm.canSuspend, act: function () { sddm.suspend() } },
                { label: textConstants.reboot, can: sddm.canReboot, act: function () { sddm.reboot() } },
                { label: textConstants.shutdown, can: sddm.canPowerOff, act: function () { sddm.powerOff() } }
            ]
            delegate: Button {
                id: power
                visible: modelData.can
                text: modelData.label
                onClicked: modelData.act()
                contentItem: Text {
                    text: power.text
                    color: "white"
                    font.pixelSize: 13
                    horizontalAlignment: Text.AlignHCenter
                    verticalAlignment: Text.AlignVCenter
                }
                background: Rectangle {
                    implicitHeight: 34
                    implicitWidth: 96
                    radius: 8
                    color: "white"
                    opacity: power.down ? 0.35 : power.hovered ? 0.25 : 0.15
                }
            }
        }
    }

    Component.onCompleted: {
        if (root.listUsers)
            password.forceActiveFocus()
        else if (nameField.text === "")
            nameField.forceActiveFocus()
        else
            password.forceActiveFocus()
    }
}
