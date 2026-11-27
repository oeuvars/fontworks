"""python -I run.py <mark>: draws one mark (scripts import the kit from this folder)."""
import os, runpy, sys
here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
for name in sys.argv[1:]:
    runpy.run_path(os.path.join(here, f"{name}.py"), run_name="__main__")
