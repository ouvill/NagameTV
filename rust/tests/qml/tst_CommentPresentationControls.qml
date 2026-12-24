import QtQuick
import QtTest
import MinimalViewer as Viewer

TestCase {
    id: testCase
    name: "CommentPresentationControls"
    when: windowShown
    visible: true
    width: 400
    height: 400
    Component {
        id: component
        Viewer.CommentPresentation {
            width: 320
            onDensitySelected: function(density) { densityMode = density; }
            onSelected: function(display) { displayMode = display; }
        }
    }
    function initTestCase() { failOnWarning(/.*/); }
    function test_only_motion_and_density_are_selectable() {
        const controls = createTemporaryObject(component, this);
        compare(controls.densityMode, "normal");
        mouseClick(findChild(controls, "density-all"));
        compare(controls.densityMode, "all");
        mouseClick(findChild(controls, "density-normal"));
        compare(controls.densityMode, "normal");
        compare(findChild(controls, "commentPlacement"), null);
        mouseClick(findChild(controls, "motion-pop"));
        compare(controls.displayMode, "pop");
        compare(findChild(controls, "commentPlacement"), null);
        mouseClick(findChild(controls, "motion-scroll"));
        compare(controls.displayMode, "scroll");
    }
}
