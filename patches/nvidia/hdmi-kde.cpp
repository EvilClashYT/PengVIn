#include "hdmi-kde-policy.h"
#include <KScreen/Config>
#include <KScreen/GetConfigOperation>
#include <KScreen/SetConfigOperation>
#include <QDeadlineTimer>
#include <QDir>
#include <QFile>
#include <QGuiApplication>
#include <QRegularExpression>
#include <QThread>
#include <iostream>
#include <stdexcept>
#include <poll.h>
#include <signal.h>
#include <sys/signalfd.h>
#include <unistd.h>

using namespace KScreen;
using namespace Hdmi;

static QString description(Profile p)
{
    return QString(p.hdr ? "HDR" : "SDR") +
           (p.vrr == Policy::Automatic ? " with Automatic VRR" : " at fixed refresh");
}

struct KdeDisplay {
    ConfigPtr config;
    OutputPtr out;
};

static KdeDisplay readDisplay(const QString &name)
{
    auto get = new GetConfigOperation;
    if (!get->exec() || !get->config())
        throw std::runtime_error("Cannot read the KDE configuration");
    auto config = get->config();
    OutputPtr found;
    for (const auto &out : config->connectedOutputs()) {
        if (out->name() == name && out->isEnabled()) {
            if (found)
                throw std::runtime_error("Ambiguous output name");
            found = out;
        }
    }
    if (!found || !found->currentMode())
        throw std::runtime_error("Cannot find an active output with that name");
    return {config, found};
}

// Block before Qt starts threads so a terminal hangup or Ctrl-C wakes the
// confirmation poll instead of terminating hdmi-kde halfway through --apply (#323).
static int watchCancellation()
{
    sigset_t mask;
    sigemptyset(&mask);
    for (int signal : {SIGHUP, SIGINT, SIGTERM, SIGQUIT, SIGPIPE})
        sigaddset(&mask, signal);
    if (sigprocmask(SIG_BLOCK, &mask, nullptr) == 0) {
        const int fd = signalfd(-1, &mask, SFD_CLOEXEC);
        if (fd >= 0)
            return fd;
    }
    throw std::runtime_error("Cannot watch for interrupted previews");
}

static bool cancelled(int fd)
{
    pollfd stop{fd, POLLIN, 0};
    return poll(&stop, 1, 0) != 0;
}

static bool keep(int fd)
{
    std::cout << "Type keep and press Enter within 15 seconds or the previous settings will be restored.\n" << std::flush;
    pollfd input[] = {{STDIN_FILENO, POLLIN, 0}, {fd, POLLIN, 0}};
    char answer[16];
    return poll(input, 2, 15000) == 1 && input[0].revents == POLLIN &&
           read(STDIN_FILENO, answer, sizeof(answer)) == 5 && QByteArrayView(answer, 5) == "keep\n";
}

static bool setProfile(const KdeDisplay &display, Profile p, const QString &mode)
{
    auto out = display.out;
    if (out->currentModeId() == mode && matches(*out, p))
        return true;
    out->setCurrentModeId(mode);
    out->setHdrEnabled(p.hdr);
    out->setWcgEnabled(p.wcg);
    if (out->capabilities().testFlag(Cap::Vrr))
        out->setVrrPolicy(p.vrr);
    auto set = new SetConfigOperation(display.config);
    return set->exec();
}

int main(int argc, char **argv) try
{
    const bool apply = argc == 3 && QByteArrayView(argv[2]) == "--apply";
    const int stop = apply ? watchCancellation() : -1;
    QGuiApplication app(argc, argv);
    const auto args = app.arguments();
    const auto name = args.value(1);
    if (!QRegularExpression("^HDMI-A-[0-9]+$").match(name).hasMatch() || args.size() != (apply ? 3 : 2))
        throw std::runtime_error("Usage: hdmi-kde HDMI-A-1 [--apply]");
    QDir drm("/sys/class/drm");
    const auto ports = drm.entryList({"card*-" + name}, QDir::Dirs);
    if (ports.size() != 1 ||
        QFileInfo(drm.filePath(ports.first() + "/device/device/driver")).canonicalFilePath().section('/', -1) != "nouveau")
        throw std::runtime_error("Select a unique Nouveau HDMI port");
    QFile bpc("/sys/module/nouveau/parameters/hdmi_bpc");
    const auto depth = bpc.open(QIODevice::ReadOnly) ? bpc.readAll().trimmed() : QByteArray{};
    const bool frl = depth == "10";
    QFile compression("/sys/module/nouveau/parameters/hdmi_dsc");
    const bool dsc = compression.open(QIODevice::ReadOnly) && compression.readAll().trimmed() == "Y";
    if (apply && (!app.platformName().startsWith("wayland") || !isatty(STDIN_FILENO) || (!frl && depth != "8")))
        throw std::runtime_error("Apply from a Wayland terminal on the experimental HDMI boot");

    auto display = readDisplay(name);
    const auto hash = display.out->hash();
    const auto mode = display.out->currentMode();
    const Profile original{display.out->isHdrEnabled(), display.out->vrrPolicy(), display.out->isWcgEnabled()};
    auto sameMode = [&](const ModePtr &current) {
        return current && current->id() == mode->id() && current->size() == mode->size() &&
               qAbs(current->refreshRate() - mode->refreshRate()) < 0.01;
    };
    auto refresh = [&] {
        display = readDisplay(name);
        if (display.out->hash() != hash)
            throw std::runtime_error("The display on this port changed");
    };

    bool changed = false;
    bool failed = true;
    try {
        for (const auto profile : choices) {
            if (!supported(*display.out, profile, frl, dsc))
                continue;
            const auto label = description(profile).toStdString();
            if (!apply) {
                std::cout << "KDE preference for " << name.toStdString() << " is " << label
                          << ". Preview only. Use --apply to negotiate with the driver.\n";
                return 0;
            }
            if (cancelled(stop))
                break;
            if (!matches(*display.out, profile)) {
                changed = true;
                const bool ok = setProfile(display, profile, mode->id());
                refresh();
                if (!sameMode(display.out->currentMode()))
                    throw std::runtime_error("Display mode changed during configuration");
                if (!ok || !supported(*display.out, profile, frl, dsc) || !matches(*display.out, profile)) {
                    std::cerr << "KDE did not confirm " << label << ".\n";
                    continue;
                }
            }
            std::cout << "KDE reports " << label << ".\n";
            if (!changed || matches(*display.out, original))
                return 0;
            if (!keep(stop)) {
                failed = false;
                break;
            }
            refresh();
            if (cancelled(stop) || !sameMode(display.out->currentMode()) || !matches(*display.out, profile))
                throw std::runtime_error("Display changed during preview");
            return 0;
        }
    } catch (const std::exception &error) {
        std::cerr << error.what() << '\n';
    }
    if (!changed)
        return 1;

    // A modeset may temporarily remove the output. Re-read the live layout
    // before each recovery attempt so other outputs keep their settings (#323).
    QDeadlineTimer deadline(5000);
    bool fallback = false;
    do {
        try {
            refresh();
            if (!sameMode(display.out->mode(mode->id())))
                fallback = true;
            const auto profile = fallback ? fixedSdr : original;
            const auto id = fallback ? display.out->currentModeId() : mode->id();
            setProfile(display, profile, id);
            refresh();
            if ((fallback || sameMode(display.out->currentMode())) && matches(*display.out, profile)) {
                std::cout << (fallback ? "KDE confirmed fixed SDR.\n" : "KDE restored the previous settings.\n");
                return failed ? 1 : 0;
            }
            if (fallback)
                break;
            fallback = true;
        } catch (const std::exception &) {
            QThread::msleep(250);
        }
    } while (!deadline.hasExpired());
    throw std::runtime_error("KDE could not restore the previous settings or fixed SDR");
}
catch (const std::exception &error)
{
    std::cerr << error.what() << '\n';
    return 1;
}
