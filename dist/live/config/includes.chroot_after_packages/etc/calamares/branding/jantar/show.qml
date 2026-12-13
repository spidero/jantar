/* The slides shown while Jantar is being installed (Polish or English, by the locale). */
import QtQuick 2.0;
import calamares.slideshow 1.0;

Presentation
{
    id: presentation
    readonly property bool pl: Qt.locale().name.substring(0, 2) === "pl"

    Timer {
        interval: 12000
        running: presentation.activatedInCalamares
        repeat: true
        onTriggered: presentation.goToNextSlide()
    }

    Slide {
        Rectangle {
            anchors.fill: parent
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#1f1a2e" }
                GradientStop { position: 0.6; color: "#5a2a3c" }
                GradientStop { position: 1.0; color: "#c0622f" }
            }
        }
        Column {
            anchors.centerIn: parent
            width: parent.width * 0.8
            spacing: 18
            Text {
                width: parent.width
                text: presentation.pl ? "Witaj w Jantarze" : "Welcome to Jantar"
                color: "#f2b25c"; font.pixelSize: 30; font.bold: true
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
            Text {
                width: parent.width
                text: presentation.pl ? "Lekkie, nowoczesne środowisko na Debianie. Instalacja potrwa kilka minut." : "A light, modern desktop on Debian. The installation takes a few minutes."
                color: "#f6dcc0"; font.pixelSize: 17
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
        }
    }

    Slide {
        Rectangle {
            anchors.fill: parent
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#1f1a2e" }
                GradientStop { position: 0.6; color: "#5a2a3c" }
                GradientStop { position: 1.0; color: "#c0622f" }
            }
        }
        Column {
            anchors.centerIn: parent
            width: parent.width * 0.8
            spacing: 18
            Text {
                width: parent.width
                text: presentation.pl ? "Wszystko w jednym pliku" : "Everything in one file"
                color: "#f2b25c"; font.pixelSize: 30; font.bold: true
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
            Text {
                width: parent.width
                text: presentation.pl ? "Ustawienia są w ~/.config/jantar/jantar.toml: skopiuj go, a odtworzysz swój pulpit na innym komputerze." : "The settings live in ~/.config/jantar/jantar.toml: copy it to bring your desktop to another computer."
                color: "#f6dcc0"; font.pixelSize: 17
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
        }
    }

    Slide {
        Rectangle {
            anchors.fill: parent
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#1f1a2e" }
                GradientStop { position: 0.6; color: "#5a2a3c" }
                GradientStop { position: 1.0; color: "#c0622f" }
            }
        }
        Column {
            anchors.centerIn: parent
            width: parent.width * 0.8
            spacing: 18
            Text {
                width: parent.width
                text: presentation.pl ? "Terminal pod F12" : "A terminal on F12"
                color: "#f2b25c"; font.pixelSize: 30; font.bold: true
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
            Text {
                width: parent.width
                text: presentation.pl ? "jantar-term zjeżdża z góry ekranu po naciśnięciu F12, z kartami i przezroczystym tłem." : "jantar-term drops down from the top of the screen on F12, with tabs and a see-through background."
                color: "#f6dcc0"; font.pixelSize: 17
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
        }
    }

    Slide {
        Rectangle {
            anchors.fill: parent
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#1f1a2e" }
                GradientStop { position: 0.6; color: "#5a2a3c" }
                GradientStop { position: 1.0; color: "#c0622f" }
            }
        }
        Column {
            anchors.centerIn: parent
            width: parent.width * 0.8
            spacing: 18
            Text {
                width: parent.width
                text: presentation.pl ? "Pluginy" : "Plugins"
                color: "#f2b25c"; font.pixelSize: 30; font.bold: true
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
            Text {
                width: parent.width
                text: presentation.pl ? "Pogoda, wykresy i inne kafelki: Ustawienia → Pluginy." : "Weather, charts and more tiles: Settings → Plugins."
                color: "#f6dcc0"; font.pixelSize: 17
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
        }
    }

    Slide {
        Rectangle {
            anchors.fill: parent
            gradient: Gradient {
                GradientStop { position: 0.0; color: "#1f1a2e" }
                GradientStop { position: 0.6; color: "#5a2a3c" }
                GradientStop { position: 1.0; color: "#c0622f" }
            }
        }
        Column {
            anchors.centerIn: parent
            width: parent.width * 0.8
            spacing: 18
            Text {
                width: parent.width
                text: presentation.pl ? "Aktualizacje" : "Updates"
                color: "#f2b25c"; font.pixelSize: 30; font.bold: true
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
            Text {
                width: parent.width
                text: presentation.pl ? "Jantar przychodzi z podpisanego repozytorium apt i aktualizuje się razem z systemem." : "Jantar comes from a signed apt repository, so it updates with the rest of the system."
                color: "#f6dcc0"; font.pixelSize: 17
                horizontalAlignment: Text.AlignHCenter; wrapMode: Text.WordWrap
            }
        }
    }
}
