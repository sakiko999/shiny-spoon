"""Optional session binding used by the release reviewer. No machine-wide settings."""
import os
import re


def review_id():
    value = os.environ.get("SMOOTHDECK_REVIEW_ID")
    if value is not None and not re.fullmatch("[0-9a-f]{32}", value):
        raise ValueError("Invalid SMOOTHDECK_REVIEW_ID. Copy the identifier from acceptance.json.")
    return value
