import QtQuick
import Quickshell.Io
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
  }
}
