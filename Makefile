# The checks that CI runs, and the web page.
CARGO ?= cargo
DEMO = demo/ripgrep.json.gz
# A function of the demo whose callers the page shows.
CALLERS = malloc

all:
	$(CARGO) build --release

check:
	$(CARGO) fmt --all --check
	$(CARGO) clippy --locked --all-targets -- -D warnings
	$(CARGO) test --locked

# The web page, in _site: pictures and a video that the window draws
# off-screen, which need Vulkan (Mesa's lavapipe will do), the Noto and DejaVu
# fonts and ffmpeg, the terminal as HTML, and reports.
site:
	rm -rf _site _shots
	mkdir -p _site/images _shots
	PICTURES=$(CURDIR)/_shots PROFILE=$(CURDIR)/$(DEMO) \
		$(CARGO) test --locked -p profv-gui -p tui pictures
	$(CARGO) build --locked -p profv
	cd demo && ../target/debug/profv info ripgrep.json.gz > ../_shots/info.txt
	cd demo && ../target/debug/profv report ripgrep.json.gz -n 10 > ../_shots/report.txt
	cd demo && ../target/debug/profv callers ripgrep.json.gz $(CALLERS) > ../_shots/callers.txt
	cp _shots/stack.png _shots/start.png _shots/flame.png _shots/functions.png _site/images
	ffmpeg -v error -y -f concat -i _shots/tour/frames.txt \
		-vf "fps=20,scale=1280:-2:flags=lanczos" -c:v libx264 -crf 22 \
		-preset slow -pix_fmt yuv420p -movflags +faststart _site/images/tour.mp4
	cp site/style.css $(DEMO) _site
	python3 site/fill.py site/index.html _shots > _site/index.html

clean:
	$(CARGO) clean
	rm -rf _site _shots

.PHONY: all check site clean
