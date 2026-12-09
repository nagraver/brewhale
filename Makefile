CARGO ?= $(if $(wildcard $(HOME)/.cargo/bin/cargo),$(HOME)/.cargo/bin/cargo,cargo)
export MACOSX_DEPLOYMENT_TARGET := 13.0

.PHONY: build app package clean
build:
	$(CARGO) build --release --locked --bin brewhale --bin brewhale-helper
	mkdir -p dist
	cp target/release/brewhale target/release/brewhale-helper dist/

app: build
	$(CARGO) build --release --locked --features gui --bin brewhale-gui
	sh scripts/build-app.sh

package: app
	CARGO="$(CARGO)" sh scripts/package.sh

clean:
	$(CARGO) clean
	rm -rf dist
