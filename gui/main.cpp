#include <QGuiApplication>
#include <QIcon>
#include <QQmlApplicationEngine>
#include <QtQml/qqmlextensionplugin.h>
#include <QQuickWindow>
#include <QTimer>

Q_IMPORT_QML_PLUGIN(WinBridgePlugin)

int main(int argc, char *argv[])
{
    QGuiApplication app(argc, argv);
    QGuiApplication::setApplicationName(QStringLiteral("WinBridge"));
    QGuiApplication::setDesktopFileName(QStringLiteral("winbridge-gui"));
    QGuiApplication::setWindowIcon(QIcon::fromTheme(QStringLiteral("application-x-ms-dos-executable")));

    QQmlApplicationEngine engine;
    QObject::connect(&engine, &QQmlApplicationEngine::objectCreationFailed, &app,
                     []() { QCoreApplication::exit(1); }, Qt::QueuedConnection);
    engine.loadFromModule("WinBridge", "Main");

    // Test hook: WINBRIDGE_GUI_SCREENSHOT=out.png [WINBRIDGE_GUI_PAGE=n] saves the window and quits.
    const QString shot = qEnvironmentVariable("WINBRIDGE_GUI_SCREENSHOT");
    if (!shot.isEmpty() && !engine.rootObjects().isEmpty()) {
        auto *win = qobject_cast<QQuickWindow *>(engine.rootObjects().constFirst());
        if (win && qEnvironmentVariableIsSet("WINBRIDGE_GUI_PAGE"))
            if (auto *sidebar = win->findChild<QObject *>(QStringLiteral("sidebar")))
                sidebar->setProperty("currentIndex", qEnvironmentVariableIntValue("WINBRIDGE_GUI_PAGE"));
        QTimer::singleShot(4000, &app, [win, shot]() {
            if (win)
                win->grabWindow().save(shot);
            QCoreApplication::quit();
        });
    }
    return app.exec();
}
