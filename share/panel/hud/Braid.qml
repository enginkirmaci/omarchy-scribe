import QtQuick
import qs.Commons
import qs.Commons as Commons

// The dot braid: two strands of pearls that rest as one line and open as the
// voice lifts, with a glint travelling out from the centre (or, while
// transcribing, a band of light moving along the strand). A final state
// collapses the pearls into the centre.
Item {
  id: root

  property real level: 0
  property bool active: true
  property bool processing: false
  property bool failed: false
  property real cleared: 0

  readonly property color tint: failed
    ? Util.mix(Commons.Color.urgent, Commons.Color.popups.text, 0.25)
    : Commons.Color.popups.text
  readonly property int count: 13

  Canvas {
    id: canvas
    anchors.fill: parent
    property real t: 0

    Timer {
      // 60 fps while the card is up; Style.reduceMotion leaves one still frame.
      interval: 16
      repeat: true
      running: root.active && !Style.reduceMotion
      onTriggered: {
        canvas.t += 0.016
        canvas.requestPaint()
      }
    }

    onWidthChanged: requestPaint()
    onHeightChanged: requestPaint()

    Connections {
      target: root
      function onLevelChanged() { canvas.requestPaint() }
      function onClearedChanged() { canvas.requestPaint() }
      function onProcessingChanged() { canvas.requestPaint() }
      function onFailedChanged() { canvas.requestPaint() }
      function onActiveChanged() { canvas.requestPaint() }
    }

    onPaint: {
      var ctx = getContext("2d")
      ctx.clearRect(0, 0, width, height)
      if (width < 8 || height < 8) return

      var mid = height / 2
      var open = Math.max(0, 1 - root.cleared)
      var pace = root.processing ? 0.8 : 2.0
      var lift = (root.processing ? 1.2 : 0.8) + root.level * (root.processing ? 2.0 : 8.6)
      var amp = lift * open
      var phase = canvas.t * pace
      var tint = root.tint
      var dotCount = root.count
      var span = width - 10

      for (var i = 0; i < dotCount; i++) {
        var nx = i / (dotCount - 1)
        var x = 6 + nx * span * (1 - root.cleared * 0.8)
        // A lens: the wave is tallest in the middle and rests at the tips.
        var envelope = Math.sin(nx * Math.PI)
        var wave = Math.sin(nx * Math.PI * 2.2 + phase) * envelope
        var d = Math.abs(nx - 0.5) * 2

        var glint
        if (root.processing) {
          glint = Math.pow(0.5 + 0.5 * Math.sin(nx * 6.283 - canvas.t * 2.0), 10)
        } else {
          glint = 0.3 + 0.7 * Math.pow(Math.max(0, Math.sin(canvas.t * 2.4 - d * 4.0)), 6)
        }

        var alpha = (0.38 + 0.55 * glint) * open
        var radius = 2.3 + 0.6 * glint
        paintPearl(ctx, x, mid + wave * amp, radius, tint, alpha)
      }
    }

    function paintPearl(ctx, x, y, radius, tint, alpha) {
      ctx.beginPath()
      ctx.arc(x, y, radius + 2.6, 0, Math.PI * 2)
      ctx.fillStyle = Util.alpha(tint, alpha * 0.13)
      ctx.fill()

      ctx.beginPath()
      ctx.arc(x, y, radius, 0, Math.PI * 2)
      ctx.fillStyle = Util.alpha(tint, alpha)
      ctx.fill()
    }
  }
}
