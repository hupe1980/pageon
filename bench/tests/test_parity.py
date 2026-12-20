from pageon_bench import cli, parity


def test_report_destination(monkeypatch, tmp_path, capsys):
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(parity, "_measure", lambda: ("123", [("shop", 0.94)]))
    assert cli.main(["paint-parity"]) == 0
    report = capsys.readouterr().out
    assert report.startswith("# Visual parity") and "| shop | 0.940 |" in report
    assert not list(tmp_path.iterdir())

    output = tmp_path / "report.md"
    assert cli.main(["paint-parity", "--out", str(output)]) == 0
    assert output.read_text() == report
    assert not capsys.readouterr().out
    assert cli.main(["paint-parity", "--out", str(tmp_path)]) == 2
    assert "Cannot write report" in capsys.readouterr().err


def test_missing_fixtures(monkeypatch, capsys):
    monkeypatch.setattr(parity, "_measure", lambda: ("123", []))
    assert cli.main(["paint-parity"]) == 2
    assert "No HTML fixtures" in capsys.readouterr().err
