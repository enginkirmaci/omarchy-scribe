import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// The history list inside the Scribe card: a search line, the entries newest
// first, and one call to `pasteRequested` per entry.
//
// The list filters in memory over the entries the daemon wrote, so nothing is
// read again while typing. The fold matches `history::fold` in the daemon:
// `İ`, `I`, `ı` and `i` all become `i` and everything else lowercases, so
// `istanbul` finds `İstanbul` and a Turkish keyboard's `ı` finds `i`.
//
// The card is a KeyboardPanel, so this file is also where the keyboard lives:
// the search line takes focus when the card opens, Up/Down move the cursor,
// Return pastes the cursored entry (or the newest one) and Escape closes.
Item {
  id: root

  // Entries as `scribe history --json` prints them: newest first, each with
  // id, started_at (epoch ms), text, model and language.
  property var entries: []
  // The entry the keyboard is on, as an index into `filtered`, or -1. Typing
  // resets it, so Return acts on the top match again.
  property int cursor: -1

  readonly property var filtered: root.computeFiltered()
  readonly property int count: root.filtered.length
  // Every entry that has text, whatever the query: an empty history reads
  // differently from a search that found nothing.
  readonly property int total: root.countAll()
  readonly property alias searchField: field

  signal pasteRequested(string id)
  signal closeRequested()

  function fold(text) {
    return String(text || "").replace(/[İIı]/g, "i").toLowerCase()
  }

  function computeFiltered() {
    var query = root.fold(String(field.text || "").trim())
    var list = root.entries || []
    var out = []
    for (var index = 0; index < list.length; index++) {
      var entry = list[index]
      if (!entry || typeof entry !== "object") continue
      var text = String(entry.text || "")
      if (text.trim() === "") continue
      if (query !== "" && root.fold(text).indexOf(query) < 0) continue
      out.push(entry)
    }
    return out
  }

  function countAll() {
    var list = root.entries || []
    var total = 0
    for (var index = 0; index < list.length; index++) {
      var entry = list[index]
      if (entry && typeof entry === "object" && String(entry.text || "").trim() !== "") total++
    }
    return total
  }

  function reset() {
    field.text = ""
    root.cursor = -1
  }

  function currentEntry() {
    if (root.count === 0) return null
    if (root.cursor >= 0 && root.cursor < root.count) return root.filtered[root.cursor]
    return root.filtered[0]
  }

  function moveCursor(delta) {
    if (root.count === 0) return
    var next = root.cursor < 0 ? (delta > 0 ? 0 : root.count - 1) : root.cursor + delta
    next = Math.max(0, Math.min(root.count - 1, next))
    root.cursor = next
    list.positionViewAtIndex(next, ListView.Contain)
  }

  function activate() {
    var entry = root.currentEntry()
    if (entry) root.pasteRequested(String(entry.id))
  }

  // `12 Mar 09:41` for this year and `12 Mar 2025` for older entries. The
  // timestamps are epoch ms, so the entry lands in the reader's own timezone;
  // Qt's formatter has no locale argument, so the month name follows the
  // system locale rather than the card's language.
  function when(ms) {
    var value = Number(ms || 0)
    if (!(value > 0)) return ""
    var date = new Date(value)
    var format = date.getFullYear() === (new Date()).getFullYear() ? "d MMM HH:mm" : "d MMM yyyy"
    return Qt.formatDateTime(date, format)
  }

  // One row, two lines: a transcript can be a paragraph, so it folds to its
  // scroll-free form and stops after two lines.
  function preview(text) {
    return String(text || "").replace(/\s+/g, " ").trim()
  }

  function meta(entry) {
    var when = root.when(entry.started_at)
    var model = String(entry.model || "").replace("scribe_", "")
    if (model === "") return when
    return when === "" ? model : when + " · " + model
  }

  implicitHeight: column.implicitHeight
  width: parent ? parent.width : Style.space(320)

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Column {
    id: column
    width: parent.width
    spacing: Style.space(6)

    Item {
      width: parent.width
      implicitHeight: field.implicitHeight

      TextField {
        id: field
        width: parent.width
        placeholderText: strings.t("panel.search")
        font.pixelSize: Style.font.bodySmall
        verticalPadding: Style.space(5)

        onTextChanged: root.cursor = -1
        onAccepted: root.activate()
        Keys.onDownPressed: function(event) {
          root.moveCursor(1)
          event.accepted = true
        }
        Keys.onUpPressed: function(event) {
          root.moveCursor(-1)
          event.accepted = true
        }
        Keys.onEscapePressed: function(event) {
          root.closeRequested()
          event.accepted = true
        }
      }
    }

    Text {
      width: parent.width
      visible: root.count === 0
      textFormat: Text.PlainText
      text: String(field.text || "").trim() !== ""
        ? (root.total === 0 ? strings.t("panel.noHistory") : strings.t("panel.noMatches"))
        : strings.t("panel.noHistory")
      color: Commons.Color.popups.text
      opacity: 0.6
      font.family: Style.font.family
      font.pixelSize: Style.font.bodySmall
      horizontalAlignment: Text.AlignHCenter
      topPadding: Style.space(6)
      bottomPadding: Style.space(6)
    }

    ListView {
      id: list
      width: parent.width
      height: root.count === 0 ? 0 : Math.min(list.contentHeight, Style.space(196))
      visible: root.count > 0
      clip: true
      model: root.filtered
      spacing: Style.space(2)
      boundsBehavior: Flickable.StopAtBounds

      delegate: Item {
        id: row

        required property int index
        required property var modelData

        readonly property bool selected: root.cursor === row.index

        width: ListView.view ? ListView.view.width : 0
        implicitHeight: lines.implicitHeight + Style.space(10)

        Rectangle {
          anchors.fill: parent
          radius: Style.cornerRadius
          color: row.selected
            ? Util.alpha(Commons.Color.accent, 0.16)
            : (hover.hovered ? Util.alpha(Commons.Color.foreground, 0.07) : "transparent")
        }

        Column {
          id: lines
          anchors.left: parent.left
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          anchors.leftMargin: Style.space(6)
          anchors.rightMargin: Style.space(6)
          spacing: Style.space(1)

          Text {
            width: parent.width
            textFormat: Text.PlainText
            text: root.meta(row.modelData)
            color: Commons.Color.popups.text
            opacity: 0.55
            font.family: Style.font.family
            font.pixelSize: Style.font.caption
            elide: Text.ElideRight
            maximumLineCount: 1
          }

          Text {
            width: parent.width
            textFormat: Text.PlainText
            text: root.preview(row.modelData.text)
            color: Commons.Color.popups.text
            font.family: Style.font.family
            font.pixelSize: Style.font.bodySmall
            wrapMode: Text.Wrap
            maximumLineCount: 2
            elide: Text.ElideRight
          }
        }

        HoverHandler {
          id: hover
        }

        MouseArea {
          anchors.fill: parent
          cursorShape: Qt.PointingHandCursor
          onClicked: {
            root.cursor = row.index
            root.pasteRequested(String(row.modelData.id))
          }
        }
      }
    }
  }
}
