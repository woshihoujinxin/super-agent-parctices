#!/usr/bin/env python3
"""CLI entry for the modular IM Bridge (see bridge_core.py / providers/)."""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from bridge_core import main

if __name__ == "__main__":
    main()
