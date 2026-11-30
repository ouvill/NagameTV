import QtQuick
import QtTest
import MinimalViewer as Viewer

TestCase {
    name: "OverlayVisibility"
    when: windowShown
    Component {
        id: component
        Viewer.OverlayVisibility {
            hideDelay: 60
            navigationHideDelay: 150
        }
    }
    SignalSpy { id: navigationIdle; signalName: "navigationIdle" }
    property var overlay
    function initTestCase() {
        failOnWarning(/.*/);
    }
    function init() {
        overlay = createTemporaryObject(component, this);
        verify(overlay !== null);
        navigationIdle.clear();
        navigationIdle.target = overlay;
    }
    function test_play_stop_and_activity() {
        wait(100);
        compare(overlay.controlsVisible, true);
        overlay.playing = true;
        tryCompare(overlay, "controlsVisible", false);
        overlay.reveal();
        compare(overlay.controlsVisible, true);
        tryCompare(overlay, "controlsVisible", false);
        overlay.playing = false;
        compare(overlay.controlsVisible, true);
        wait(100);
        compare(overlay.controlsVisible, true);
    }
    function test_pin_cancels_deadline_and_release_restarts() {
        overlay.playing = true;
        overlay.pinned = true;
        wait(100);
        compare(overlay.controlsVisible, true);
        overlay.pinned = false;
        compare(overlay.controlsVisible, true);
        tryCompare(overlay, "controlsVisible", false);
        overlay.pinned = true;
        compare(overlay.controlsVisible, true);
    }
    function test_disable_cancels_timeout() {
        overlay.playing = true;
        overlay.enabled = false;
        wait(100);
        compare(overlay.controlsVisible, true);
    }
    function test_dismiss_hides_playing_controls_until_next_activity() {
        overlay.playing = true;
        overlay.dismiss();
        compare(overlay.controlsVisible, false);
        overlay.reveal();
        compare(overlay.controlsVisible, true);
        overlay.pinned = true;
        overlay.dismiss();
        compare(overlay.controlsVisible, true);
        overlay.playing = false;
        overlay.pinned = false;
        overlay.dismiss();
        compare(overlay.controlsVisible, true);
    }
    function test_window_exit_hides_immediately_and_reentry_restarts_timeout() {
        overlay.playing = true;
        overlay.pointerExited();
        compare(overlay.controlsVisible, false);
        overlay.pointerActivity();
        compare(overlay.controlsVisible, true);
        tryCompare(overlay, "controlsVisible", false);
    }
    function test_pin_released_after_window_exit_does_not_reveal_controls() {
        overlay.playing = true;
        overlay.pinned = true;
        overlay.pointerExited();
        compare(overlay.controlsVisible, true);
        // Qt delivers Leave to the native observer before clearing button hover.
        overlay.pinned = false;
        compare(overlay.controlsVisible, false);
        overlay.pinned = true;
        compare(overlay.controlsVisible, true);
        overlay.pointerActivity();
        overlay.pinned = false;
        compare(overlay.controlsVisible, true);
        tryCompare(overlay, "controlsVisible", false);
    }
    function test_stopped_playback_remains_visible_outside_window() {
        overlay.pointerExited();
        compare(overlay.controlsVisible, true);
        overlay.playing = true;
        compare(overlay.controlsVisible, false);
        overlay.playing = false;
        compare(overlay.controlsVisible, true);
    }
    function test_keyboard_navigation_keeps_controls_until_idle() {
        overlay.playing = true;
        overlay.navigating = true;
        wait(100);
        compare(overlay.controlsVisible, true);
        overlay.keyActivity();
        wait(100);
        compare(navigationIdle.count, 0);
        navigationIdle.wait(500);
        compare(overlay.controlsVisible, true);
        compare(overlay.mayHide, false);
    }
    function test_navigation_idle_waits_for_playback_and_pins() {
        overlay.navigating = true;
        wait(250);
        compare(navigationIdle.count, 0);
        overlay.playing = true;
        overlay.pinned = true;
        wait(250);
        compare(navigationIdle.count, 0);
        overlay.pinned = false;
        navigationIdle.wait(500);
        overlay.navigating = false;
        overlay.keyActivity();
        wait(250);
        compare(navigationIdle.count, 1);
    }
}
