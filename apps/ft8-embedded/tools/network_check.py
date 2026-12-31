"""Exercise TCP, FT8 PCM, and NP logging using built release executables."""
import argparse
import array
import csv
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time


def check(server, measure, folder):
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port = listener.getsockname()[1]

    conf = folder / "server.conf"
    conf.write_text(
        f"bind=127.0.0.1:{port}\ntoken=test-token\ncall=JA1ABC\ngrid=PM95\n"
        "mode=np\nname=TAROYAMA\nauto_seq=3\nsingle_shot=true\n"
    )

    def request(command, token="test-token"):
        with socket.create_connection(("127.0.0.1", port), timeout=20) as conn:
            conn.sendall(f"{token} {command}\n".encode())
            with conn.makefile("r", encoding="utf-8") as stream:
                lines = stream.read().splitlines()
        assert lines[-1] == ".", lines
        return lines[:-1]

    def tx(expected):
        reply = request("TX")
        assert reply[0] == "OK PCM", reply[:1]
        assert reply[-1].split("\t")[-1] == expected, reply[-1]
        pcm = bytes.fromhex(reply[1].split("\t")[1])
        assert len(pcm) == 240000 and pcm[:8000] == bytes(8000)
        assert request("SENT " + expected)[0].startswith("OK ")

    def rx(text):
        wave = array.array("h")
        wave.frombytes(subprocess.check_output([measure, text, "1470"]))
        if sys.byteorder != "little":
            wave.byteswap()
        pcm = array.array("h", [0]) * 120000
        for i in range(len(wave) * 2 // 3):
            j = i * 3 // 2
            pcm[4000 + i] = wave[j] if i % 2 == 0 else (wave[j] + wave[j + 1]) // 2
        if sys.byteorder != "little":
            pcm.byteswap()
        raw = pcm.tobytes()
        assert request("RX " + raw[:16000].hex())[0] == "OK WAIT"
        reply = request("RX " + raw[16000:].hex())
        assert reply[0] == "OK SLOT", reply
        assert any(line.startswith("RX\t") and line.endswith("\t" + text) for line in reply), reply

    with subprocess.Popen([server, conf], cwd=folder) as process:
        try:
            for attempt in range(100):
                try:
                    assert request("STATUS", "bad-token")[0].startswith("ERR ")
                    break
                except ConnectionRefusedError:
                    if process.poll() is not None or attempt == 99:
                        raise
                    time.sleep(0.05)
            assert request("RESET_RX") == ["OK RESET", "AUTO_RUN\t0\t0\tIDLE"]
            assert any(line.startswith("TX\t") and line.endswith("CQ NP JA1ABC PM95")
                       for line in request("CQ"))
            tx("CQ NP JA1ABC PM95")
            rx("JA1ABC JA3XYZ -08")
            report = next(line.split("\t")[-1] for line in request("STATUS")
                          if line.startswith("TX\t"))
            assert report.startswith("JA3XYZ JA1ABC R"), report
            tx(report)
            rx("JA1ABC JA3XYZ RRR")
            rx("OP JIROYAMA73")
            tx("OP TAROYAMA73")
            with (folder / "qso.csv").open(newline="") as log:
                entries = list(csv.DictReader(log))
            assert len(entries) == 1, entries
            assert entries[0]["call"] == "JA3XYZ"
            assert entries[0]["received_report"] == "-8"
            assert entries[0]["remarks"] == "NP MY_NAME=TAROYAMA HIS_NAME=JIROYAMA"
            assert "AUTOSEQ\t3" in request("STATUS")
            before = conf.read_text()
            assert request("SET_AUTOSEQ 2")[0].startswith("ERR ")
            assert conf.read_text() == before
            assert request("SET_AUTOSEQ 7", "bad-token")[0].startswith("ERR ")
            assert conf.read_text() == before
            assert request("SET_AUTOSEQ 7") == ["OK RESTART", "AUTOSEQ\t7"]
            for attempt in range(80):
                try:
                    ready = request("STATUS")
                    if ready == [
                        "OK WAIT", "AUTOSEQ\t7", "TX_HZ\t1500.00", "AUTO_RUN\t0\t0\tIDLE"
                    ]:
                        break
                except (ConnectionRefusedError, ConnectionResetError):
                    if process.poll() is not None:
                        raise
                time.sleep(0.05)
            else:
                raise AssertionError("server did not restart with AutoSeq 7")
            assert conf.read_text() == before.replace("auto_seq=3", "auto_seq=7")
            with (folder / "qso.csv").open(newline="") as log:
                assert list(csv.DictReader(log)) == entries

            saved = conf.read_text()
            conf.write_text(saved + "\ncq_grid=invalid\n")
            assert request("RESTART")[0].startswith("ERR config check failed")
            assert "AUTOSEQ\t7" in request("STATUS")
            conf.write_text(saved.replace("mode=np", "mode=standard")
                            + "\ncq_grid=false\ncq_scope=JA\nsend_rrr=true\n")
            assert request("RESTART") == ["OK RESTART"]
            for attempt in range(80):
                try:
                    if request("STATUS")[0] == "OK WAIT":
                        break
                except (ConnectionRefusedError, ConnectionResetError):
                    if process.poll() is not None:
                        raise
                time.sleep(0.05)
            else:
                raise AssertionError("server did not reload the externally edited file")
            assert "TX\t1500.00\tCQ JA JA1ABC" in request("CQ")
            setup = request("GET_SETUP")
            assert "CFG\tcq_scope=JA" in setup
            assert not any("token=" in line or "rigctld=" in line for line in setup)
            saved = conf.read_text()
            assert request("SETUP " + b"token=replace\n".hex())[0].startswith("ERR ")
            assert request("SETUP " + b"cq_grid=not-a-bool\n".hex())[0].startswith("ERR ")
            assert conf.read_text() == saved
            payload = b"cq_scope=DX\ncq_grid=true\nauto_seq=1\n"
            assert request("SETUP " + payload.hex(), "bad-token")[0].startswith("ERR ")
            assert request("SETUP " + payload.hex()) == ["OK RESTART"]
            for _ in range(80):
                try:
                    if "AUTOSEQ\t1" in request("STATUS"):
                        break
                except (ConnectionRefusedError, ConnectionResetError):
                    if process.poll() is not None:
                        raise
                time.sleep(0.05)
            else:
                raise AssertionError("uploaded setup did not take effect")
            assert "TX\t1500.00\tCQ DX JA1ABC PM95" in request("CQ")
            assert "token=test-token\n" in conf.read_text()
        finally:
            process.terminate()
            process.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    parser.add_argument("measure", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        check(args.server.resolve(), args.measure.resolve(), Path(temp))
    print("TCP, PCM, NP CSV, and authenticated setup validation and restart verified")
