cmake_minimum_required(VERSION 3.21)
project(winbridge-gui VERSION 0.10.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(Qt6 6.5 REQUIRED COMPONENTS Gui Qml Quick QuickControls2 QuickTest)
qt_standard_project_setup(REQUIRES 6.5)
# QTP0004 exists since Qt 6.8; qt_policy() fails on unknown policies, so guard it for 6.5-6.7.
if(QT_KNOWN_POLICY_QTP0004)
    qt_policy(SET QTP0004 NEW)
endif()

# The QML module is a static library so the app and the tests share it.
qt_add_library(winbridge_qml STATIC)
qt_add_qml_module(winbridge_qml
    URI WinBridge
    OUTPUT_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR}/WinBridge
    SOURCES backend.h backend.cpp
    QML_FILES
        qml/Main.qml
        qml/components/Sidebar.qml
        qml/components/PageHeader.qml
        qml/components/StatusBadge.qml
        qml/components/AppDelegate.qml
        qml/components/AppSettingsDialog.qml
        qml/components/OutputView.qml
        qml/pages/AppsPage.qml
        qml/pages/InspectPage.qml
        qml/pages/RuntimesPage.qml
        qml/pages/LogsPage.qml
        qml/pages/SystemPage.qml
        qml/pages/SettingsPage.qml
        qml/pages/ProfilesPage.qml
)
target_link_libraries(winbridge_qml PRIVATE Qt6::Gui Qt6::Qml Qt6::Quick Qt6::QuickControls2)

qt_add_executable(winbridge-gui main.cpp)
target_link_libraries(winbridge-gui PRIVATE winbridge_qmlplugin Qt6::Gui Qt6::Qml Qt6::Quick Qt6::QuickControls2)
install(TARGETS winbridge-gui RUNTIME DESTINATION bin)

# GUI tests: Qt Quick Test against the real winbridge CLI in an isolated WINBRIDGE_HOME.
enable_testing()
qt_add_executable(tst_gui tests/tst_main.cpp)
target_link_libraries(tst_gui PRIVATE winbridge_qmlplugin Qt6::Gui Qt6::Qml Qt6::Quick Qt6::QuickControls2 Qt6::QuickTest)
target_compile_definitions(tst_gui PRIVATE QUICK_TEST_SOURCE_DIR="${CMAKE_CURRENT_SOURCE_DIR}/tests")
# Through run.sh: tst_gui on its own would modify the real WinBridge configuration and apps.
set(WINBRIDGE_CLI "${CMAKE_CURRENT_SOURCE_DIR}/../target/release/winbridge" CACHE FILEPATH "winbridge CLI the GUI tests run against")
add_test(NAME gui COMMAND sh ${CMAKE_CURRENT_SOURCE_DIR}/tests/run.sh ${WINBRIDGE_CLI} $<TARGET_FILE:tst_gui>)
