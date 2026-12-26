

APP_NAME 		?=rust-sql-studio
GIT_HASH 		?=$(shell git describe --tags --always)
COMMITER 		?=$(shell git log -1 --pretty=format:'%ae')
TIME 			?=$(shell date +%s)
BUILD_INFO 		?=-X main.Name=$(name) -X main.Author=$(COMMITER) -X main.Commit=$(GIT_HASH) -X main.Time=$(TIME)
SERVE_OS    	:= $(shell uname -s | tr '[:upper:]' '[:lower:]')
TARGETARCH  	?=$(shell uname -m)
DIST_NAME 		:=$(APP_NAME)-$(SERVE_OS)-$(TARGETARCH)

run0:
	cargo run

build0:
	SQLX_OFFLINE=true RUSTFLAGS="-C target-feature=+crt-static" BUILDING_INFO='$(BUILD_INFO)' cargo build --release --manifest-path=./Cargo.toml
	mv target/release/$(APP_NAME) target/release/$(DIST_NAME)

start:
	@mv ./target/release/$(DIST_NAME) ./ 2>&1 | true
	./$(DIST_NAME)

# macOS app bundle, dmg, and pkg for Apple Silicon (arm64) and Intel (x86_64), under dist/.
package:
	sh packaging/macos/package.sh
