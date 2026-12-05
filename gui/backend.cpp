#include "backend.h"

#include <QDesktopServices>
#include <QFile>
#include <QFileInfo>
#include <QProcess>
#include <QStandardPaths>
#include <QStringDecoder>
#include <QUrl>

static QString findWinbridge()
{
    const QString env = qEnvironmentVariable("WINBRIDGE_BIN");
    if (!env.isEmpty() && QFileInfo(env).isExecutable())
        return env;
    if (QFileInfo(QStringLiteral("/usr/local/bin/winbridge")).isExecutable())
        return QStringLiteral("/usr/local/bin/winbridge");
    return QStandardPaths::findExecutable(QStringLiteral("winbridge"));
}

Backend::Backend(QObject *parent) : QObject(parent), m_exe(findWinbridge()) {}

void Backend::call(const QStringList &args, const QJSValue &callback, const QJSValue &onOutput)
{
    if (m_exe.isEmpty()) {
        if (callback.isCallable())
            callback.call({QJSValue(127), QJSValue(QString()), QJSValue(tr("winbridge executable not found"))});
        return;
    }
    auto *proc = new QProcess(this);
    auto err = std::make_shared<QString>();
    // Stateful: a UTF-8 sequence split across two stderr chunks must not turn into U+FFFD.
    auto errDecoder = std::make_shared<QStringDecoder>(QStringDecoder::Utf8);
    ++m_busy;
    emit busyChanged();
    // QJSValue::call() swallows exceptions (e.g. JSON.parse on unexpected output); log them.
    const QString what = args.join(u' ');
    const auto check = [what](const QJSValue &result) {
        if (result.isError())
            qWarning().noquote() << "winbridge" << what << "callback failed:" << result.toString();
    };
    connect(proc, &QProcess::readyReadStandardError, this, [proc, err, errDecoder, onOutput, check]() mutable {
        const QString chunk = errDecoder->decode(proc->readAllStandardError());
        err->append(chunk);
        if (onOutput.isCallable())
            check(onOutput.call({QJSValue(chunk)}));
    });
    connect(proc, &QProcess::finished, this, [this, proc, err, errDecoder, callback, check](int code, QProcess::ExitStatus status) mutable {
        err->append(errDecoder->decode(proc->readAllStandardError()));
        const QString out = QString::fromUtf8(proc->readAllStandardOutput());
        if (callback.isCallable())
            check(callback.call({QJSValue(status == QProcess::NormalExit ? code : -1), QJSValue(out), QJSValue(*err)}));
        proc->deleteLater();
        --m_busy;
        emit busyChanged();
    });
    connect(proc, &QProcess::errorOccurred, this, [proc, err](QProcess::ProcessError e) {
        if (e == QProcess::FailedToStart) {
            err->append(proc->errorString());
            // NormalExit so the callback sees 127 ("command not found"), not the -1 used for crashes.
            emit proc->finished(127, QProcess::NormalExit);
        }
    });
    proc->setProcessChannelMode(QProcess::SeparateChannels);
    proc->start(m_exe, args);
    proc->closeWriteChannel();
}

bool Backend::launch(const QStringList &args)
{
    return !m_exe.isEmpty() && QProcess::startDetached(m_exe, args);
}

void Backend::openPath(const QString &path)
{
    QDesktopServices::openUrl(QUrl::fromLocalFile(path));
}

QString Backend::localPath(const QUrl &url) const
{
    return url.toLocalFile();
}

QString Backend::readTail(const QString &path, int maxLines) const
{
    QFile f(path);
    if (!f.open(QIODevice::ReadOnly | QIODevice::Text))
        return tr("Cannot open %1: %2").arg(path, f.errorString());
    // Logs can be large; only the last 4 MiB are read.
    const qint64 window = 4 * 1024 * 1024;
    if (f.size() > window)
        f.seek(f.size() - window);
    const QStringList lines = QString::fromUtf8(f.readAll()).split(u'\n');
    return lines.mid(qMax(0, lines.size() - maxLines)).join(u'\n');
}
