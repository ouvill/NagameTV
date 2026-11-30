import QtQuick

// UI-only inactivity state. The native window observer supplies activity without
// grabbing input from buttons, sliders, or scrolling views.
Item {
    id: overlay
    enum PointerLocation { Inside, Outside }
    property bool playing: false
    property bool pinned: false
    // Keyboard focus on a control keeps it visible until input stops for
    // navigationHideDelay; then the owner returns focus to the video.
    property bool navigating: false
    property int hideDelay: 3200
    property int navigationHideDelay: 5000
    property bool controlsVisible: true
    readonly property bool mayHide: enabled && playing && !pinned && !navigating
    readonly property bool navigationMayEnd: enabled && playing && !pinned && navigating
    signal navigationIdle
    // Keep the window exit across the subsequent hover/popup unpin notifications.
    QtObject {
        id: pointer
        property int location: OverlayVisibility.Inside
    }

    function reveal() {
        controlsVisible = true;
        if (mayHide)
            timeout.restart();
        else
            timeout.stop();
        keyActivity();
    }
    function keyActivity() {
        if (navigationMayEnd)
            navigationTimeout.restart();
        else
            navigationTimeout.stop();
    }
    function dismiss() {
        if (!mayHide) return;
        timeout.stop();
        controlsVisible = false;
    }
    function syncVisibility() {
        if (mayHide && pointer.location === OverlayVisibility.Outside) {
            timeout.stop();
            controlsVisible = false;
        } else {
            reveal();
        }
    }
    function pointerActivity() {
        pointer.location = OverlayVisibility.Inside;
        reveal();
    }
    function pointerExited() {
        pointer.location = OverlayVisibility.Outside;
        syncVisibility();
    }
    onMayHideChanged: syncVisibility()
    onNavigationMayEndChanged: keyActivity()
    Timer {
        id: timeout
        interval: overlay.hideDelay
        repeat: false
        onTriggered: if (overlay.mayHide)
            overlay.controlsVisible = false
    }
    Timer {
        id: navigationTimeout
        interval: overlay.navigationHideDelay
        repeat: false
        onTriggered: if (overlay.navigationMayEnd)
            overlay.navigationIdle()
    }
    Component.onCompleted: reveal()
}
