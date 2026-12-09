from aberp_cam.fanuc_check import check_program

GOOD = """%
O1001 (JOB)
G17 G54 G40 G49 G80 G90 G94
G21
G54
M05
G28 G91 Z0
G90
(TC_T5)
M6 T5
M3 S2000
G0 G43 Z22.000 H5
G0 X20.000 Y20.000
G0 Z14.000
G98
G81 X20.000 Y20.000 Z-3.403 F120.000 R14.000
G81 X20.000 Y40.000 Z-3.403 F120.000 R14.000
G80
G0 Z22.000
M05
G17 G54 G90 G80 G40
M30
%
"""

# What FreeCAD's fanuc post writes with no machine definition (ADR-0129 F2).
DEGRADED = """(Begin preamble)
G90
G21
M5
M6 T1
G43 H1
M3 S2000
G0 Z18.000
G98
G81 X20.000 Y20.000 Z0.000 R16.000 F120.000
G80
G0 Z18.000
(Begin postamble)
"""


def test_good_program_passes():
    assert check_program(GOOD, program_number=1001) == []


def test_program_without_machine_definition_is_caught():
    v = check_program(DEGRADED, program_number=1001)
    assert "first line is not the % tape mark" in v
    assert "last line is not the % tape mark" in v
    assert "second line is not the program number O1001" in v
    assert "program does not end with M30 before the closing %" in v
    assert any(m.startswith("G43 without a Z word") for m in v)


def test_wrong_program_number():
    assert "second line is not the program number O2002" in check_program(GOOD, program_number=2002)


def test_cycle_missing_r_plane():
    text = GOOD.replace("G81 X20.000 Y40.000 Z-3.403 F120.000 R14.000", "G81 X20.000 Y40.000 Z-3.403 F120.000")
    assert any(m.startswith("G81 block without R") for m in check_program(text, program_number=1001))


def test_missing_g80_before_rapid():
    text = GOOD.replace("G80\n", "")
    assert any("no G80" in m for m in check_program(text, program_number=1001))


def test_cycle_before_length_offset():
    text = GOOD.replace("G0 G43 Z22.000 H5", "G0 Z22.000")
    assert any(m.startswith("cycle runs before G43 H5") for m in check_program(text, program_number=1001))


def test_empty_program():
    assert check_program("", program_number=1) == ["program is empty"]
