# The checks that CI runs, and the web page.
CARGO ?= cargo
DEMO = demo/demo.eprof

all:
	$(CARGO) build --release

check:
	$(CARGO) fmt --all --check
	$(CARGO) clippy --locked --all-targets -- -D warnings
	$(CARGO) test --locked

# The web page, in _site: pictures that the window draws off-screen, which
# need Vulkan (Mesa's lavapipe will do) and the DejaVu fonts, the terminal as
# HTML, and reports.
site:
	rm -rf _site _shots
	mkdir -p _site/images _shots
	PICTURES=$(CURDIR)/_shots PROFILE=$(CURDIR)/$(DEMO) \
		$(CARGO) test --locked -p profv-gui -p tui pictures
	$(CARGO) build --locked -p profv
	cd demo && ../target/debug/profv info demo.eprof > ../_shots/info.txt
	cd demo && ../target/debug/profv report demo.eprof -n 8 > ../_shots/report.txt
	cd demo && ../target/debug/profv callers demo.eprof SPROF-DEMO::FIB > ../_shots/callers.txt
	cp _shots/stack-markers.png _shots/start.png _shots/flame.png \
		_shots/functions.png _shots/markers.png _site/images
	cp site/style.css $(DEMO) _site
	python3 site/fill.py site/index.html _shots > _site/index.html

clean:
	$(CARGO) clean
	rm -rf _site _shots

.PHONY: all check site clean
