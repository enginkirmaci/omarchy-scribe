import QtQuick
import Quickshell
import Quickshell.Wayland
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// The Scribe dictation HUD.
//
// It takes the Omarchy OSD card's footprint and replaces the microphone glyph
// with a dot braid in the spirit of Hex's dot scope: a resting line of pearls
// that a voice opens into a wave, a light band travelling out from the centre,
// and a trail that lingers for a moment.
//
// The daemon summons it with `omarchy-shell shell summon scribe.panel <json>`
// at the start of a dictation, drives it through the `scribe.hud` IPC target,
// and never waits for it. `scribe.panel` is the bar widget's target, so the two
// surfaces have separate methods. Final states carry a duration and the card
// hides itself; a recording card hides itself if the daemon goes quiet.
Item {
  id: root

  property var shell: null
  property var manifest: null

  property bool opened: false
  property string phase: ""
  property string message: ""
  property int duration: 0
  property real targetLevel: 0
  property real level: targetLevel
  // 0 while a state is live, 1 once it has cleared. Animated by the final state.
  property real cleared: 0

  readonly property bool recording: phase === "listening" || phase === "recording"
  readonly property bool processing: phase === "transcribing"
  readonly property bool failed: phase === "error"
  readonly property bool finalState: phase === "done" || phase === "no_speech" || phase === "error"

  // The voice level is fed at 10 Hz. Interpolating in the shell keeps the
  // pearls from stepping between those updates.
  Behavior on level {
    enabled: !Style.reduceMotion
    NumberAnimation { duration: 110; easing.type: Easing.OutCubic }
  }

  function apply(raw) {
    var data = {}
    try { data = JSON.parse(raw || "{}") || {} } catch (error) { return }
    var next = String(data.phase || "")
    if (next === "") return
    root.phase = next
    root.message = String(data.message || "")
    root.duration = Math.max(0, Number(data.duration || 0))
    root.targetLevel = Math.max(0, Math.min(1, Number(data.level || 0)))
    if (root.finalState) {
      root.cleared = 0
      clearDelay.stop()
      clearAnimation.stop()
      // A failure shows its coral braid for a beat before it leaves; a
      // finished dictation clears from the middle out at once.
      if (root.phase === "error") clearDelay.restart()
      else clearAnimation.restart()
      hideTimer.interval = Math.max(200, root.duration)
      hideTimer.restart()
      watchdog.stop()
      demo.stop()
    } else {
      hideTimer.stop()
      clearDelay.stop()
      clearAnimation.stop()
      root.cleared = 0
      watchdog.restart()
    }
  }

  function open(raw) {
    apply(raw)
    root.opened = true
    if (isDemo(raw)) {
      demo.restart()
      watchdog.restart()
    }
  }

  function isDemo(raw) {
    try { return (JSON.parse(raw || "{}") || {}).demo === true } catch (error) { return false }
  }

  function update(raw) {
    apply(raw)
    if (!root.opened) root.opened = true
  }

  function close() {
    // `shell.hide()` calls this method back; without the guard the two would
    // recurse until the stack gives out.
    if (!root.opened) return
    hideTimer.stop()
    watchdog.stop()
    demo.stop()
    clearDelay.stop()
    clearAnimation.stop()
    root.opened = false
    if (root.shell && typeof root.shell.hide === "function")
      root.shell.hide((root.manifest && root.manifest.id) || "scribe.panel")
  }

  Timer {
    id: hideTimer
    repeat: false
    onTriggered: root.close()
  }

  // The daemon re-summons an in-progress card every two seconds. If it stops
  // doing that (crash, shell restart, a missed push), the card clears itself.
  Timer {
    id: watchdog
    interval: 5000
    repeat: false
    onTriggered: root.close()
  }

  NumberAnimation {
    id: clearAnimation
    target: root
    property: "cleared"
    from: 0
    to: 1
    duration: Style.duration(300)
    easing.type: Easing.OutCubic
  }

  Timer {
    id: clearDelay
    interval: 600
    repeat: false
    onTriggered: clearAnimation.restart()
  }

  // `{"demo": true}` drives the braid from a synthetic voice so the look can be
  // judged without a microphone or a daemon.
  Timer {
    id: demo
    interval: 60
    repeat: true
    onTriggered: {
      root.targetLevel = 0.12 + 0.62 * Math.pow(0.5 + 0.5 * Math.sin(Date.now() / 620), 2)
      watchdog.restart()
    }
  }

  ShellIpc {
    target: "scribe.hud"

    function update(raw: string): string {
      root.update(raw)
      return "ok"
    }
    function show(raw: string): string {
      root.open(raw)
      return "ok"
    }
    function hide(): string {
      root.close()
      return "ok"
    }
    function state(): string {
      return root.opened ? "open" : "closed"
    }
    function ping(): string {
      return "ok"
    }
  }

  OverlayWindow {
    id: window
    shown: root.opened
    shownKeyboardFocus: WlrKeyboardFocus.None
    WlrLayershell.namespace: "scribe-hud"
    mask: Region {}

    // Same geometry as Omarchy's OSD card: it takes the OSD's place, not a new
    // place on screen.
    readonly property int pad: Style.space(16)
    readonly property int braidWidth: Style.space(88)
    readonly property int messageWidth: Style.space(190)
    readonly property int gap: Style.space(14)

    BorderSurface {
      id: card
      width: card.borderLeft + window.pad + window.braidWidth + window.gap + window.messageWidth
        + window.pad + card.borderRight
      height: card.borderTop + window.pad + Style.space(28) + window.pad + card.borderBottom
      anchors.horizontalCenter: parent.horizontalCenter
      anchors.bottom: parent.bottom
      anchors.bottomMargin: Style.space(67)
      color: Util.alpha(Commons.Color.background, 0.97)
      borderSpec: Border.surfaceSpec("popups", "border", Commons.Color.popups.border,
        Math.max(1, Style.space(2)))
      radius: Style.cornerRadius
      opacity: root.opened ? 1 : 0

      Behavior on opacity {
        enabled: !Style.reduceMotion
        NumberAnimation { duration: Style.duration(150); easing.type: Easing.OutCubic }
      }

      Braid {
        id: braid
        width: window.braidWidth
        height: Style.space(28)
        anchors.left: parent.left
        anchors.leftMargin: card.borderLeft + window.pad
        anchors.verticalCenter: parent.verticalCenter
        level: root.level
        active: root.opened
        processing: root.processing
        failed: root.failed
        cleared: root.cleared
      }

      Text {
        anchors.left: braid.right
        anchors.leftMargin: window.gap
        anchors.verticalCenter: parent.verticalCenter
        width: window.messageWidth
        text: root.message
        textFormat: Text.PlainText
        color: Commons.Color.popups.text
        font.family: Style.font.family
        font.bold: true
        font.pixelSize: Style.font.title
        elide: Text.ElideRight
        maximumLineCount: 1
      }
    }
  }
}
