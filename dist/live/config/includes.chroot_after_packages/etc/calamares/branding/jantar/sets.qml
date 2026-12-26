/* The installer's page with the sets of programs: any number of them, none for Jantar as it
   is on this image. They are downloaded during the installation (module jantar-metapackage-installer).
   sets.js is made from dist/sets by tools/live.sh. */
import io.calamares.core 1.0
import io.calamares.ui 1.0

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

import "sets.js" as Data

Rectangle {
    id: page
    width: parent ? parent.width : 640
    height: parent ? parent.height : 540
    color: "#fbf6f0"

    // The language chosen on the first page.
    readonly property var languages: ["en", "pl", "de", "es", "fr", "lt", "lv", "et", "nb"]
    property string lang: "en"
    function readLanguage() {
        // "name" of the list's locale is unset for the default one; Qt's locale is set
        // by Calamares when the language changes.
        const code = Qt.locale().name.substring(0, 2)
        lang = languages.indexOf(code) >= 0 ? code : "en"
    }
    function tr(strings) { return strings[lang] || strings.en }

    property var chosen: []
    property bool online: true
    readonly property var totals: {
        let sum = { download: 0, disk: 0 }
        for (const set of Data.sets)
            if (chosen.indexOf(set.id) >= 0) {
                sum.download += set.download
                sum.disk += set.disk
            }
        return sum
    }

    function toggle(id) {
        // In the page's order, whatever order they were clicked in.
        chosen = Data.sets.map(set => set.id)
                          .filter(item => (chosen.indexOf(item) >= 0) !== (item === id))
        report()
    }

    // The choice as the summary shows it: the sets' names. The module that installs them
    // knows the names in every language.
    function report() {
        config.packageChoice = Data.sets.filter(set => chosen.indexOf(set.id) >= 0)
                                        .map(set => tr(set.name)).join(", ")
    }
    onLangChanged: report()

    function gigabytes(mb) { return (mb / 1000).toLocaleString(Qt.locale(), "f", 1) + " GB" }

    // Whether Debian's server answers: asked again until it does, since the network is
    // often joined only now.
    function checkNetwork() {
        const request = new XMLHttpRequest()
        request.onreadystatechange = function() {
            if (request.readyState === XMLHttpRequest.DONE)
                page.online = request.status >= 200 && request.status < 400
        }
        request.open("HEAD", "http://deb.debian.org/debian/dists/stable/Release")
        request.send()
    }

    Component.onCompleted: {
        readLanguage()
        checkNetwork()
    }
    onVisibleChanged: if (visible) readLanguage()
    Timer {
        interval: 4000
        repeat: true
        running: page.visible
        onTriggered: { page.readLanguage(); if (!page.online) page.checkNetwork() }
    }

    readonly property var texts: ({
        title: { en: "Choose your Jantar", pl: "Wybierz swojego Jantara", de: "Wählen Sie Ihr Jantar", es: "Elige tu Jantar", fr: "Choisissez votre Jantar", lt: "Pasirinkite savo „Jantar“", lv: "Izvēlieties savu Jantar", et: "Vali oma Jantar", nb: "Velg din Jantar" },
        intro: { en: "Tick as many sets of programs as you like. With none you get Jantar as you see it now. Sets can be added and removed later, too.",
                 pl: "Zaznacz dowolnie wiele zestawów programów. Bez żadnego dostaniesz Jantara takiego, jak teraz. Zestawy można też dodać i usunąć później.",
                 de: "Wählen Sie beliebig viele Programmpakete. Ohne Auswahl erhalten Sie Jantar so, wie Sie es jetzt sehen. Pakete lassen sich auch später hinzufügen und entfernen.",
                 es: "Marca todos los conjuntos de programas que quieras. Sin ninguno tendrás Jantar tal como lo ves ahora. También se pueden añadir y quitar después.",
                 fr: "Cochez autant d’ensembles de programmes que vous voulez. Sans aucun, vous aurez Jantar tel que vous le voyez. On peut aussi en ajouter et en retirer plus tard.",
                 lt: "Pažymėkite tiek programų rinkinių, kiek norite. Be jų turėsite „Jantar“ tokį, kokį matote dabar. Rinkinius galima pridėti ir pašalinti ir vėliau.",
                 lv: "Atzīmējiet tik programmu komplektu, cik vēlaties. Bez tiem iegūsiet Jantar tādu, kādu redzat tagad. Komplektus var pievienot un noņemt arī vēlāk.",
                 et: "Märgi nii palju programmikomplekte, kui soovid. Ilma nendeta saad Jantari sellisena, nagu seda praegu näed. Komplekte saab lisada ja eemaldada ka hiljem.",
                 nb: "Kryss av for så mange programsett du vil. Uten noen får du Jantar slik du ser det nå. Sett kan også legges til og fjernes senere." },
        none: { en: "No additional programs", pl: "Bez dodatkowych programów", de: "Keine zusätzlichen Programme", es: "Sin programas adicionales", fr: "Aucun programme supplémentaire", lt: "Be papildomų programų", lv: "Bez papildu programmām", et: "Lisaprogramme pole", nb: "Ingen ekstra programmer" },
        total: { en: "To download: about %1. Free disk space needed besides the system: about %2.",
                 pl: "Do pobrania: ok. %1. Potrzebne wolne miejsce na dysku oprócz systemu: ok. %2.",
                 de: "Herunterzuladen: etwa %1. Zusätzlich zum System nötiger freier Speicherplatz: etwa %2.",
                 es: "Descarga: unos %1. Espacio libre necesario además del sistema: unos %2.",
                 fr: "À télécharger : environ %1. Espace disque libre nécessaire en plus du système : environ %2.",
                 lt: "Atsisiųsti: apie %1. Be sistemos dar reikia laisvos vietos diske: apie %2.",
                 lv: "Jālejupielādē: aptuveni %1. Papildus sistēmai vajadzīgā brīvā vieta diskā: aptuveni %2.",
                 et: "Alla laadida: umbes %1. Lisaks süsteemile vajalik vaba kettaruum: umbes %2.",
                 nb: "Å laste ned: omtrent %1. Ledig diskplass som trengs i tillegg til systemet: omtrent %2." },
        offline: { en: "No internet connection. Connect now (the network icon on the panel); otherwise Jantar is installed without these programs and offers them later.",
                   pl: "Brak połączenia z internetem. Połącz się teraz (ikona sieci na pasku), inaczej Jantar zainstaluje się bez tych programów i zaproponuje je później.",
                   de: "Keine Internetverbindung. Verbinden Sie sich jetzt (Netzwerksymbol in der Leiste), sonst wird Jantar ohne diese Programme installiert und bietet sie später an.",
                   es: "Sin conexión a internet. Conéctate ahora (icono de red del panel); si no, Jantar se instalará sin estos programas y los ofrecerá después.",
                   fr: "Pas de connexion internet. Connectez-vous maintenant (icône réseau du panneau), sinon Jantar sera installé sans ces programmes et les proposera plus tard.",
                   lt: "Nėra interneto ryšio. Prisijunkite dabar (tinklo piktograma skydelyje), kitaip „Jantar“ bus įdiegtas be šių programų ir pasiūlys jas vėliau.",
                   lv: "Nav interneta savienojuma. Pievienojieties tagad (tīkla ikona panelī), citādi Jantar tiks instalēts bez šīm programmām un piedāvās tās vēlāk.",
                   et: "Internetiühendus puudub. Loo ühendus kohe (võrguikoon paneelil), muidu paigaldatakse Jantar ilma nende programmideta ja pakub neid hiljem.",
                   nb: "Ingen internettforbindelse. Koble til nå (nettverksikonet på panelet), ellers installeres Jantar uten disse programmene og tilbyr dem senere." }
    })

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 18
        spacing: 10

        Text {
            Layout.fillWidth: true
            text: page.tr(page.texts.title)
            color: "#2a1f2e"; font.pixelSize: 22; font.bold: true
        }
        Text {
            Layout.fillWidth: true
            text: page.tr(page.texts.intro)
            color: "#5b4a55"; font.pixelSize: 13; wrapMode: Text.WordWrap
        }

        ListView {
            id: list
            Layout.fillWidth: true
            Layout.fillHeight: true
            clip: true
            spacing: 8
            boundsBehavior: Flickable.StopAtBounds
            model: Data.sets
            ScrollBar.vertical: ScrollBar { policy: list.contentHeight > list.height ? ScrollBar.AlwaysOn : ScrollBar.AsNeeded }

            delegate: Rectangle {
                id: card
                required property var modelData
                readonly property bool ticked: page.chosen.indexOf(modelData.id) >= 0
                width: ListView.view.width - 14
                height: Math.max(58, words.implicitHeight + 18)
                radius: 8
                color: ticked ? "#fdebd3" : mouse.containsMouse ? "#fffaf3" : "#ffffff"
                border.width: activeFocus || ticked ? 2 : 1
                border.color: ticked ? "#c0622f" : activeFocus ? "#f2b25c" : "#e4d8cc"

                activeFocusOnTab: true
                Keys.onSpacePressed: page.toggle(modelData.id)
                Accessible.role: Accessible.CheckBox
                Accessible.name: page.tr(modelData.name)
                Accessible.description: page.tr(modelData.description)
                Accessible.checkable: true
                Accessible.checked: ticked
                Accessible.onPressAction: page.toggle(modelData.id)

                MouseArea {
                    id: mouse
                    anchors.fill: parent
                    hoverEnabled: true
                    cursorShape: Qt.PointingHandCursor
                    onClicked: page.toggle(card.modelData.id)
                }
                Rectangle {
                    id: box
                    anchors { left: parent.left; leftMargin: 14; verticalCenter: parent.verticalCenter }
                    width: 22; height: 22; radius: 5
                    color: card.ticked ? "#c0622f" : "#ffffff"
                    border.width: 1
                    border.color: card.ticked ? "#c0622f" : "#a8988c"
                    Text {
                        anchors.centerIn: parent
                        visible: card.ticked
                        text: "✓"
                        color: "#ffffff"; font.pixelSize: 16; font.bold: true
                    }
                }
                Column {
                    id: words
                    anchors { left: box.right; leftMargin: 14; right: size.left; rightMargin: 12; verticalCenter: parent.verticalCenter }
                    spacing: 2
                    Text {
                        width: parent.width
                        text: page.tr(card.modelData.name)
                        color: "#2a1f2e"; font.pixelSize: 15; font.bold: true
                    }
                    Text {
                        width: parent.width
                        text: page.tr(card.modelData.description)
                        color: "#5b4a55"; font.pixelSize: 12; wrapMode: Text.WordWrap
                    }
                }
                Text {
                    id: size
                    anchors { right: parent.right; rightMargin: 14; verticalCenter: parent.verticalCenter }
                    text: page.gigabytes(card.modelData.disk)
                    color: "#8a6a55"; font.pixelSize: 13
                }
            }
        }

        Text {
            Layout.fillWidth: true
            text: page.chosen.length === 0 ? page.tr(page.texts.none)
                : page.tr(page.texts.total).arg(page.gigabytes(page.totals.download)).arg(page.gigabytes(page.totals.download + page.totals.disk))
            color: "#2a1f2e"; font.pixelSize: 13; wrapMode: Text.WordWrap
        }
        Rectangle {
            Layout.fillWidth: true
            visible: page.chosen.length > 0 && !page.online
            implicitHeight: warning.implicitHeight + 16
            radius: 6
            color: "#fbe0d6"
            border.color: "#c0622f"
            Text {
                id: warning
                anchors { left: parent.left; right: parent.right; margins: 10; verticalCenter: parent.verticalCenter }
                text: page.tr(page.texts.offline)
                color: "#6b2410"; font.pixelSize: 13; wrapMode: Text.WordWrap
            }
        }
    }
}
