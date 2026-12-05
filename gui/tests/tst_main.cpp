#include <QtQml/qqmlextensionplugin.h>
#include <QtQuickTest/quicktest.h>

#include <cstdio>
#include <cstdlib>

Q_IMPORT_QML_PLUGIN(WinBridgePlugin)

// The tests rename apps and change global settings: never against the user's real data.
// tests/run.sh (and ctest) set up a throwaway WINBRIDGE_HOME.
int main(int argc, char **argv)
{
    const char *home = std::getenv("WINBRIDGE_HOME");
    if (!home || !*home) {
        std::fprintf(stderr, "tst_gui: run it through tests/run.sh (WINBRIDGE_HOME is not set)\n");
        return 2;
    }
#ifdef QUICK_TEST_SOURCE_DIR
    QTEST_SET_MAIN_SOURCE_PATH
    return quick_test_main(argc, argv, "winbridge_gui", QUICK_TEST_SOURCE_DIR);
#else
    QTEST_SET_MAIN_SOURCE_PATH
    return quick_test_main(argc, argv, "winbridge_gui", nullptr);
#endif
}
