// Feed one 12 kHz mono PCM slot to the unmodified JTDX 2.2.159 backend.
// Use the release's commons.h so the layout matches lib/jt9com.f90.
#include "commons.h"
#include <QCoreApplication>
#include <QProcess>
#include <QSharedMemory>
#include <QTemporaryDir>
#include <QUuid>
#include <cstdio>
#include <cstring>

int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    if (argc != 3) {
        std::fprintf(stderr, "usage: jtdx_slot /path/to/jtdxjt9 /path/to/share/jtdx < slot.s16\n");
        return 2;
    }
    QTemporaryDir temp;
    QSharedMemory memory(QUuid::createUuid().toString());
    if (!temp.isValid() || !memory.create(sizeof(dec_data_t))) return 3;
    auto *slot = static_cast<dec_data_t *>(memory.data());
    std::memset(slot, 0, sizeof(*slot));
    if (std::fread(slot->d2, sizeof(short), 180000, stdin) != 180000) return 4;
    auto &p = slot->params;
    std::memset(p.mycall, ' ', sizeof(p.mycall));
    std::memset(p.mybcall, ' ', sizeof(p.mybcall));
    std::memset(p.hiscall, ' ', sizeof(p.hiscall));
    std::memset(p.hisbcall, ' ', sizeof(p.hisbcall));
    std::memset(p.hisgrid, ' ', sizeof(p.hisgrid));
    p.nmode = p.ntxmode = 8;
    p.ntrperiod = 15;
    p.nutc = 120000;
    p.nfa = 200;
    p.nfb = 3000;
    p.nftx = p.nfqso = 1500;
    p.napwid = 5;
    p.nmt = 1;
    p.ncandthin = 100;
    p.nft8cycles = p.nft8swlcycles = 3;
    p.nft8rxfsens = 2;
    p.newdat = p.ndiskdat = p.nstophint = true;
    p.lcommonft8b = p.lhideft8dupes = true;
    p.lft8lowth = p.lft8subpass = true;

    QProcess backend;
    backend.setWorkingDirectory(temp.path());
    backend.setProcessChannelMode(QProcess::ForwardedErrorChannel);
    backend.start(argv[1], {"-s", memory.key(), "-t", ".", "-a", ".", "-r", argv[2], "-w", "0"});
    if (!backend.waitForStarted()) return 5;
    QByteArray data;
    while (!data.contains("<DecodeFinished>") && backend.waitForReadyRead(30000))
        data += backend.readAllStandardOutput();
    std::fwrite(data.data(), 1, data.size(), stdout);
    // jt9a waits for .lock after each decode. Stop the isolated child after its last flush.
    if (backend.state() != QProcess::NotRunning) {
        backend.terminate();
        if (!backend.waitForFinished(2000)) {
            backend.kill();
            backend.waitForFinished();
        }
    }
    return data.contains("<DecodeFinished>") ? 0 : 6;
}
