"""freecadcmd entry point for the ADR-0129 CAM runner.

    FREECAD_USER_HOME=<own dir> ABERP_CAM_REQUEST=<request.json> \
    ABERP_CAM_OUT_DIR=<empty dir> freecadcmd <this file>

freecadcmd runs this file with a module name other than "__main__" and
treats extra argv entries as documents to open, so inputs come from the
environment and the work starts unconditionally at import.
"""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from aberp_cam.fc_runner import entrypoint  # noqa: E402

entrypoint()
