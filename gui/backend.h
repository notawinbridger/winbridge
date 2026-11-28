#pragma once

#include <QJSValue>
#include <QObject>
#include <QString>
#include <QStringList>
#include <QUrl>
#include <QtQml/qqmlregistration.h>

// Bridge to the `winbridge` CLI. The GUI never reimplements backend logic:
// every action is a `winbridge ... [--json]` invocation, so GUI and CLI behave identically.
class Backend : public QObject {
    Q_OBJECT
    QML_ELEMENT
    QML_SINGLETON
    Q_PROPERTY(QString executable READ executable CONSTANT)
    Q_PROPERTY(int busy READ busy NOTIFY busyChanged)

public:
    explicit Backend(QObject *parent = nullptr);

    QString executable() const { return m_exe; }
    int busy() const { return m_busy; }

    // Run `winbridge args...`; calls callback(exitCode, stdout, stderr) when done.
    // onOutput (optional) receives stderr chunks while it runs (download progress, installer messages).
    Q_INVOKABLE void call(const QStringList &args, const QJSValue &callback, const QJSValue &onOutput = QJSValue());
    // Start `winbridge args...` detached (running applications outlive the GUI).
    Q_INVOKABLE bool launch(const QStringList &args);
    Q_INVOKABLE void openPath(const QString &path);
    Q_INVOKABLE QString localPath(const QUrl &url) const;
    // Last `maxLines` lines of a text file (log viewer).
    Q_INVOKABLE QString readTail(const QString &path, int maxLines) const;

signals:
    void busyChanged();

private:
    QString m_exe;
    int m_busy = 0;
};
