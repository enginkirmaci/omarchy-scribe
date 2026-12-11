import QtQuick
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// Bar state for Scribe. The daemon pushes a versioned document through
// `omarchy-shell -q scribe.panel update <json>` after every phase or
// transcript change; the five-second status read is only a fallback for a
// shell restart, a missed push, or a daemon that has gone away.
BarWidget {
  id: root
  moduleName: "scribe.panel"

  property bool daemonRunning: false
  property string phase: ""
  property string transcript: ""
  property string lastError: ""

  // The card behind the bar icon: actions and the seven settings the daemon
  // edits. Settings are read with `scribe settings --json` and written one key
  // at a time; the daemon validates, so the card only reports its answer.
  property bool panelOpen: false
  property var settings: null
  property string feedback: ""
  property bool feedbackError: false
  property bool saving: false

  readonly property var injectOptions: ["auto", "live", "deferred"]
  readonly property var commitOptions: ["vad", "manual"]
  readonly property var modelOptions: ["scribe_v3_live", "scribe_v2_realtime"]
  readonly property var languageOptions: ["auto", "tr", "en", "de", "fr", "es"]

  function close() {
    panelOpen = false
  }

  function openPanel() {
    panelOpen = true
    feedback = ""
    feedbackError = false
    refreshSettings()
  }

  function refreshSettings() {
    if (loadProcess.running) return
    loadProcess.running = true
  }

  function applySettings(raw) {
    try {
      var data = JSON.parse(String(raw || "{}"))
      if (data && typeof data === "object") settings = data
    } catch (error) {
      settings = null
    }
    if (!settings) {
      feedback = strings.t("panel.settingsUnavailable")
      feedbackError = true
    }
  }

  function cycle(list, current) {
    var index = list.indexOf(String(current || ""))
    return list[(index + 1) % list.length]
  }

  function setSetting(key, value) {
    if (saving) return
    saving = true
    feedback = ""
    feedbackError = false
    setProcess.command = ["scribe", "settings", "set", String(key), String(value)]
    setProcess.running = true
  }

  function vadStep(delta) {
    if (!settings) return
    var next = Math.round((Number(settings.vad_silence_threshold_secs) + delta) * 10) / 10
    if (next < 0) next = 0
    if (next > 10) next = 10
    setSetting("vad_silence_threshold_secs", next.toFixed(1))
  }

  function shortModel(name) {
    return String(name || "").replace("scribe_", "")
  }

  readonly property string glyph: {
    if (!daemonRunning) return "\u{F036C}" // md-microphone
    if (phase === "finalising") return "\u{F0772}" // md-loading
    if (phase === "error") return "\u{F0028}" // md-alert_circle
    return "\u{F036C}"
  }

  readonly property bool urgent: daemonRunning && (phase === "recording" || phase === "error")

  readonly property string stateLabel: {
    if (!daemonRunning) return strings.t("state.notRunning")
    if (phase === "recording") return strings.t("state.recording")
    if (phase === "finalising") return strings.t("state.finalising")
    if (phase === "error") return strings.t("state.error")
    if (phase === "connecting") return strings.t("state.connecting")
    return strings.t("state.idle")
  }

  // The bar tooltip uses Text.PlainText, so this is already a safe sink for
  // model output. Keep the string bounded so a long take cannot become a
  // screen-sized tooltip.
  readonly property string tooltip: {
    if (!daemonRunning) return stateLabel
    var text = String(transcript || "")
    if (text.length > 240) text = text.substring(0, 239) + "…"
    return text !== "" ? strings.t("tooltip.last").arg(text) : stateLabel
  }

  function setNotRunning() {
    daemonRunning = false
    phase = ""
    transcript = ""
    lastError = ""
  }

  function applyDocument(data) {
    if (!data || typeof data !== "object") {
      setNotRunning()
      return
    }
    // A pushed document is versioned. The status command is the unversioned
    // fallback and has the same phase/transcript fields under their status
    // names.
    if (data.version !== undefined && data.version !== 1) {
      setNotRunning()
      return
    }
    var nextPhase = String(data.phase || "")
    if (nextPhase === "") {
      setNotRunning()
      return
    }
    daemonRunning = true
    phase = nextPhase
    transcript = String(data.transcript !== undefined ? data.transcript : (data.last_transcript || ""))
    lastError = String(data.error !== undefined ? data.error : (data.last_error || ""))
  }

  function applyRaw(raw) {
    var text = String(raw || "").trim()
    if (text === "") {
      setNotRunning()
      return
    }
    try {
      applyDocument(JSON.parse(text))
    } catch (error) {
      setNotRunning()
    }
  }

  function refresh() {
    if (statusProcess.running) return
    statusProcess.running = true
  }

  visible: true
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  Commons.Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  Commons.ShellIpc {
    target: "scribe.panel"

    function update(raw: string): void {
      root.applyRaw(raw)
    }
  }

  Process {
    id: statusProcess
    command: ["scribe", "status", "--json"]
    stdout: StdioCollector {
      id: statusOutput
      waitForEnd: true
      onStreamFinished: root.applyRaw(statusOutput.text)
    }
    stderr: StdioCollector {}
    onExited: function(exitCode) {
      if (exitCode !== 0) root.setNotRunning()
    }
  }

  Timer {
    // The push is the fast path. This is only a fallback for a missed push,
    // a shell restart or a daemon that exited while the shell stayed up.
    interval: 15000
    running: true
    repeat: true
    onTriggered: root.refresh()
  }

  Component.onCompleted: root.refresh()

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.glyph
    active: root.urgent
    activeColor: Commons.Color.urgent
    dimmed: !root.daemonRunning
    tooltipText: root.tooltip
    pressFeedbackButtons: Qt.NoButton
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.LeftButton) {
        if (root.panelOpen) root.close()
        else root.openPanel()
      }
    }
  }

  Process {
    id: loadProcess
    command: ["scribe", "settings", "--json"]
    stdout: StdioCollector {
      id: loadOutput
      waitForEnd: true
      onStreamFinished: root.applySettings(loadOutput.text)
    }
    stderr: StdioCollector {}
  }

  Process {
    id: setProcess
    stdout: StdioCollector {
      id: setOutput
      waitForEnd: true
      onStreamFinished: root.applySettings(setOutput.text)
    }
    stderr: StdioCollector {
      id: setError
      waitForEnd: true
      onStreamFinished: {
        var text = String(setError.text || "").trim()
        if (text !== "") {
          root.feedback = text.replace(/^scribe:\s*/, "")
          root.feedbackError = true
        }
      }
    }
    onExited: function(exitCode) {
      root.saving = false
      if (exitCode === 0) {
        root.feedback = strings.t("panel.saved")
        root.feedbackError = false
        root.refreshSettings()
        root.refresh()
      }
    }
  }

  PopupCard {
    id: card
    anchorItem: root
    owner: root
    bar: root.bar
    open: root.panelOpen
    padding: Style.space(12)
    contentWidth: card.fittedContentWidth(Style.space(320))
    contentHeight: card.fittedContentHeight(column.implicitHeight, Style.space(520))

    Column {
      id: column
      width: parent.width
      spacing: Style.space(8)

      Item {
        width: parent.width
        implicitHeight: title.implicitHeight

        Text {
          id: title
          textFormat: Text.PlainText
          text: "Scribe"
          color: Commons.Color.popups.text
          font.family: Style.font.family
          font.pixelSize: Style.font.title
          font.bold: true
        }

        Text {
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          textFormat: Text.PlainText
          text: "\uf00d"
          color: Commons.Color.popups.text
          font.family: Style.font.family
          font.pixelSize: Style.font.body
          opacity: closeArea.containsMouse ? 1 : 0.6

          MouseArea {
            id: closeArea
            anchors.fill: parent
            anchors.margins: -Style.space(6)
            hoverEnabled: true
            onClicked: root.close()
          }
        }
      }

      Text {
        width: parent.width
        textFormat: Text.PlainText
        text: root.stateLabel
        color: Commons.Color.popups.text
        opacity: 0.7
        font.family: Style.font.family
        font.pixelSize: Style.font.bodySmall
        elide: Text.ElideRight
      }

      Text {
        width: parent.width
        textFormat: Text.PlainText
        text: root.settings
          ? (root.settings.key_present ? strings.t("panel.keyPresent") : strings.t("panel.keyMissing"))
          : strings.t("panel.settingsUnavailable")
        color: root.settings && root.settings.key_present
          ? Commons.Color.popups.text
          : Commons.Color.urgent
        opacity: root.settings && root.settings.key_present ? 0.7 : 1
        font.family: Style.font.family
        font.pixelSize: Style.font.bodySmall
      }

      Row {
        width: parent.width
        spacing: Style.space(6)

        Button {
          text: root.phase === "recording" ? strings.t("panel.stop") : strings.t("panel.start")
          fontSize: Style.font.bodySmall
          horizontalPadding: Style.space(10)
          onClicked: {
            root.bar.run("scribe toggle")
            root.refresh()
          }
        }

        Button {
          text: strings.t("panel.copy")
          fontSize: Style.font.bodySmall
          horizontalPadding: Style.space(10)
          onClicked: root.bar.run("scribe copy-last")
        }

        Button {
          text: strings.t("panel.paste")
          fontSize: Style.font.bodySmall
          horizontalPadding: Style.space(10)
          onClicked: root.bar.run("scribe paste-last")
        }
      }

      PanelSeparator { width: parent.width }

      Repeater {
        model: [
          { key: "inject", label: strings.t("panel.injection"), options: root.injectOptions },
          { key: "commit", label: strings.t("panel.commit"), options: root.commitOptions },
          { key: "model", label: strings.t("panel.model"), options: root.modelOptions },
          { key: "language", label: strings.t("panel.language"), options: root.languageOptions }
        ]

        Item {
          width: column.width
          implicitHeight: Math.max(labelText.implicitHeight, valueButton.implicitHeight)

          Text {
            id: labelText
            anchors.left: parent.left
            anchors.verticalCenter: parent.verticalCenter
            textFormat: Text.PlainText
            text: modelData.label
            color: Commons.Color.popups.text
            opacity: 0.7
            font.family: Style.font.family
            font.pixelSize: Style.font.bodySmall
          }

          Button {
            id: valueButton
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            enabled: !root.saving && root.settings !== null
            text: {
              if (!root.settings) return "—"
              var value = root.settings[modelData.key]
              if (modelData.key === "model") return root.shortModel(value)
              return String(value)
            }
            fontSize: Style.font.bodySmall
            horizontalPadding: Style.space(8)
            onClicked: {
              if (!root.settings) return
              root.setSetting(modelData.key, root.cycle(modelData.options, root.settings[modelData.key]))
            }
          }
        }
      }

      Item {
        width: parent.width
        implicitHeight: Math.max(vadLabel.implicitHeight, vadRow.implicitHeight)

        Text {
          id: vadLabel
          anchors.left: parent.left
          anchors.verticalCenter: parent.verticalCenter
          textFormat: Text.PlainText
          text: strings.t("panel.vad")
          color: Commons.Color.popups.text
          opacity: 0.7
          font.family: Style.font.family
          font.pixelSize: Style.font.bodySmall
        }

        Row {
          id: vadRow
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          spacing: Style.space(4)

          Button {
            text: "−"
            fontSize: Style.font.bodySmall
            horizontalPadding: Style.space(6)
            enabled: !root.saving && root.settings !== null
            onClicked: root.vadStep(-0.1)
          }

          Text {
            width: Style.space(48)
            horizontalAlignment: Text.AlignHCenter
            textFormat: Text.PlainText
            text: root.settings
              ? Commons.I18n.formatNumber(Number(root.settings.vad_silence_threshold_secs), 1) + " s"
              : "—"
            color: Commons.Color.popups.text
            font.family: Style.font.family
            font.pixelSize: Style.font.bodySmall
          }

          Button {
            text: "+"
            fontSize: Style.font.bodySmall
            horizontalPadding: Style.space(6)
            enabled: !root.saving && root.settings !== null
            onClicked: root.vadStep(0.1)
          }
        }
      }

      Toggle {
        width: parent.width
        label: strings.t("panel.osd")
        checked: root.settings ? root.settings.osd === true : false
        enabled: !root.saving && root.settings !== null
        onClicked: root.setSetting("osd", root.settings && root.settings.osd ? "false" : "true")
      }

      Toggle {
        width: parent.width
        label: strings.t("panel.tones")
        checked: root.settings ? root.settings.tones === true : false
        enabled: !root.saving && root.settings !== null
        onClicked: root.setSetting("tones", root.settings && root.settings.tones ? "false" : "true")
      }

      Text {
        width: parent.width
        visible: root.feedback !== ""
        textFormat: Text.PlainText
        text: root.feedback
        color: root.feedbackError ? Commons.Color.urgent : Commons.Color.popups.text
        opacity: root.feedbackError ? 1 : 0.7
        font.family: Style.font.family
        font.pixelSize: Style.font.bodySmall
        wrapMode: Text.Wrap
      }
    }
  }
}
