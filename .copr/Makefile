# COPR invokes this as: make -f .copr/Makefile srpm outdir=<dir>
#
# COPR runs this inside mock, which redefines %{_topdir} to /builddir/build. This recipe points
# _sourcedir and _srcrpmdir explicitly and depends on neither %{_topdir} nor $(HOME).
#
# packaging/copr/tach.spec is a template: its version comes from Cargo.toml in this checkout
# (via scripts/render_packaging.py) and Source0 is an archive of this checkout, so a PR can
# build its own SRPM with no published tag or network fetch.
#
# The fallback tar excludes omit a leading `./` because GNU tar's `--exclude=./target`
# anchors at the top level and would keep nested target/ directories.

SPEC_IN := packaging/copr/tach.spec
BUILD   := $(CURDIR)/.copr-build
RENDER  := scripts/render_packaging.py

.PHONY: srpm

srpm:
	dnf -y install rpm-build python3 git
	rm -rf $(BUILD)
	mkdir -p $(BUILD) $(outdir)
	set -e; \
	V=$$(python3 $(RENDER) --print-version); \
	echo "version from Cargo.toml: $$V"; \
	python3 $(RENDER) --target copr --version "$$V" --out $(BUILD)/tach.spec; \
	TARBALL=$(BUILD)/tach-$$V.tar.gz; \
	if git rev-parse --git-dir >/dev/null 2>&1; then \
	    echo "source: git archive HEAD (the committed tree)"; \
	    git archive --format=tar.gz --prefix="tach-$$V/" -o "$$TARBALL" HEAD; \
	else \
	    echo "source: tar of the working tree (no git repository here)"; \
	    tar --exclude=.git --exclude=target --exclude=.copr-build \
	        --exclude=settings.local.json --exclude=WIP.md --exclude=__pycache__ --exclude='*.pyc' \
	        --transform "s,^[.],tach-$$V," \
	        -czf "$$TARBALL" .; \
	fi; \
	tar -tzf "$$TARBALL" > $(BUILD)/listing.txt; \
	echo "packed $$(wc -l < $(BUILD)/listing.txt) entries as tach-$$V/"; \
	if grep -qE "^tach-[^/]+/(target/|[.]git/|([.]claude/)?settings[.]local[.]json|WIP[.]md|[.]copr-build/)" $(BUILD)/listing.txt; then \
	    echo "error: the source archive contains files that must never ship:" >&2; \
	    grep -E "^tach-[^/]+/(target/|[.]git/|([.]claude/)?settings[.]local[.]json|WIP[.]md|[.]copr-build/)" $(BUILD)/listing.txt >&2; \
	    exit 1; \
	fi; \
	for f in Cargo.toml Cargo.lock LICENSE README.md man/tach.1 src/main.rs assets/tach.desktop assets/tach.svg assets/tach.png; do \
	    grep -qx "tach-$$V/$$f" $(BUILD)/listing.txt \
	        || { echo "error: the source archive is missing $$f" >&2; exit 1; }; \
	done; \
	echo "source archive verified"
	rpmbuild -bs --define '_sourcedir $(BUILD)' --define '_srcrpmdir $(outdir)' $(BUILD)/tach.spec
