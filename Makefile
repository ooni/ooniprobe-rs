CRATE := ooniprobe-passport
UDL := $(CRATE)/src/passport.udl
ANDROID_MODULE := android/passport
JNI_DIR := $(ANDROID_MODULE)/src/main/jniLibs
BINDINGS_DIR := $(ANDROID_MODULE)/src/main/java

NDK_HOME ?= $(ANDROID_NDK_HOME)

CARGO_NDK_VERSION := 4.1.2

CARGO_HOME ?= $(HOME)/.cargo
BUILD_RUSTFLAGS := $(strip $(RUSTFLAGS) \
	--remap-path-prefix=$(CURDIR)=/ooniprobe-rs \
	--remap-path-prefix=$(CARGO_HOME)=/cargo)

CARGO := RUSTFLAGS="$(BUILD_RUSTFLAGS)" cargo

ANDROID_TARGETS := \
	aarch64-linux-android \
	armv7-linux-androideabi \
	i686-linux-android \
	x86_64-linux-android

.PHONY: clean-android
clean-android:
	cargo clean -p $(CRATE)
	rm -rf $(JNI_DIR)
	rm -rf $(BINDINGS_DIR)

.PHONY: android-targets
android-targets:
	@for t in $(ANDROID_TARGETS); do \
		rustup target add $$t; \
	done

.PHONY: android-tools
android-tools:
	cargo install cargo-ndk --version $(CARGO_NDK_VERSION) --locked

.PHONY: android-so
android-so: android-targets android-tools
	ANDROID_NDK_HOME=$(NDK_HOME) $(CARGO) ndk \
		-t armeabi-v7a \
		-t arm64-v8a \
		-t x86 \
		-t x86_64 \
		-o $(JNI_DIR) \
		build -p $(CRATE) --release --locked

.PHONY: bindings
bindings:
	mkdir -p $(BINDINGS_DIR)
	$(CARGO) run -p uniffi-bindgen --locked -- \
		generate $(UDL) \
		--language kotlin \
		--out-dir $(BINDINGS_DIR)

.PHONY: aar
aar:
	cd android && ./gradlew :passport:assembleRelease

.PHONY: android
android: android-so bindings aar

XCFRAMEWORK_DIR := ios/passport.xcframework
SWIFT_DIR := ios/Sources/Passport

IPHONEOS_SDK = $(shell xcrun --sdk iphoneos --show-sdk-path)
IPHONESIMULATOR_SDK = $(shell xcrun --sdk iphonesimulator --show-sdk-path)
MIN_IOS_VERSION := 13.0

IOS_TARGETS := \
	aarch64-apple-ios \
	aarch64-apple-ios-sim \
	x86_64-apple-ios

.PHONY: ios-targets
ios-targets:
	@for t in $(IOS_TARGETS); do \
		rustup target add $$t; \
	done

.PHONY: ios-libs
ios-libs: ios-targets
	SDKROOT=$(IPHONEOS_SDK) \
	IPHONEOS_DEPLOYMENT_TARGET=$(MIN_IOS_VERSION) \
	$(CARGO) build -p $(CRATE) --target aarch64-apple-ios --release --locked

	SDKROOT=$(IPHONESIMULATOR_SDK) \
	IPHONEOS_DEPLOYMENT_TARGET=$(MIN_IOS_VERSION) \
	BINDGEN_EXTRA_CLANG_ARGS="-target arm64-apple-ios$(MIN_IOS_VERSION)-simulator" \
	$(CARGO) build -p $(CRATE) --target aarch64-apple-ios-sim --release --locked

	SDKROOT=$(IPHONESIMULATOR_SDK) \
	IPHONEOS_DEPLOYMENT_TARGET=$(MIN_IOS_VERSION) \
	BINDGEN_EXTRA_CLANG_ARGS="-target x86_64-apple-ios$(MIN_IOS_VERSION)-simulator" \
	$(CARGO) build -p $(CRATE) --target x86_64-apple-ios --release --locked

.PHONY: ios-universal-sim
ios-universal-sim: ios-libs
	@mkdir -p target/ios-simulator-universal/release
	lipo -create \
		target/aarch64-apple-ios-sim/release/libpassport.a \
		target/x86_64-apple-ios/release/libpassport.a \
		-output target/ios-simulator-universal/release/libpassport.a

.PHONY: ios-bindings
ios-bindings:
	@mkdir -p $(SWIFT_DIR)
	$(CARGO) run -p uniffi-bindgen --locked -- \
		generate $(UDL) \
		--language swift \
		--out-dir $(SWIFT_DIR)

.PHONY: ios-xcframework
ios-xcframework: ios-universal-sim ios-bindings
	@rm -rf $(XCFRAMEWORK_DIR)
	cp $(SWIFT_DIR)/ooniprobeFFI.modulemap $(SWIFT_DIR)/module.modulemap
	
	xcodebuild -create-xcframework \
		-library target/aarch64-apple-ios/release/libpassport.a -headers $(SWIFT_DIR) \
		-library target/ios-simulator-universal/release/libpassport.a -headers $(SWIFT_DIR) \
		-output $(XCFRAMEWORK_DIR)

.PHONY: ios-swift-package
ios-swift-package: ios-xcframework
	@rm -f ios/passport.xcframework.zip
	cd ios && zip -qry passport.xcframework.zip passport.xcframework
	./maven/ios/create-swift-package ios/passport.xcframework.zip ios/Package.swift

.PHONY: ios
ios: ios-swift-package

DESKTOP_DIR := desktop
DESKTOP_RESOURCES := $(DESKTOP_DIR)/src/main/resources
DESKTOP_BINDINGS_DIR := $(DESKTOP_DIR)/src/main/kotlin

MACOS_TARGETS := \
	aarch64-apple-darwin \
	x86_64-apple-darwin

.PHONY: clean-desktop
clean-desktop:
	cargo clean -p $(CRATE)
	rm -rf $(DESKTOP_RESOURCES)
	rm -rf $(DESKTOP_BINDINGS_DIR)

.PHONY: desktop-bindings
desktop-bindings:
	@mkdir -p $(DESKTOP_BINDINGS_DIR)
	$(CARGO) run -p uniffi-bindgen --locked -- \
		generate $(UDL) \
		--language kotlin \
		--out-dir $(DESKTOP_BINDINGS_DIR)

.PHONY: linux/x86_64
linux/x86_64:
	rustup target add x86_64-unknown-linux-gnu
	$(CARGO) build -p $(CRATE) --target x86_64-unknown-linux-gnu --release --locked

.PHONY: linux/aarch64
linux/aarch64:
	rustup target add aarch64-unknown-linux-gnu
	$(CARGO) build -p $(CRATE) --target aarch64-unknown-linux-gnu --release --locked

.PHONY: desktop-linux
desktop-linux:
	@mkdir -p $(DESKTOP_RESOURCES)/linux-x86-64
	cp target/x86_64-unknown-linux-gnu/release/libpassport.so $(DESKTOP_RESOURCES)/linux-x86-64/

	@mkdir -p $(DESKTOP_RESOURCES)/linux-aarch64
	cp target/aarch64-unknown-linux-gnu/release/libpassport.so $(DESKTOP_RESOURCES)/linux-aarch64/

	$(MAKE) desktop-jar OS_NAME=linux

.PHONY: macos-targets
macos-targets:
	@for t in $(MACOS_TARGETS); do \
		rustup target add $$t; \
	done

.PHONY: macos-libs
macos-libs: macos-targets
	$(CARGO) build -p $(CRATE) --target aarch64-apple-darwin --release --locked
	$(CARGO) build -p $(CRATE) --target x86_64-apple-darwin --release --locked	

.PHONY: desktop-macos
desktop-macos: macos-libs
	@mkdir -p $(DESKTOP_RESOURCES)/darwin-universal
	lipo -create \
		target/aarch64-apple-darwin/release/libpassport.dylib \
		target/x86_64-apple-darwin/release/libpassport.dylib \
		-output $(DESKTOP_RESOURCES)/darwin-universal/libpassport.dylib

	$(MAKE) desktop-jar OS_NAME=macos

.PHONY: windows
windows:
	rustup target add x86_64-pc-windows-gnu
	$(CARGO) build -p $(CRATE) --target x86_64-pc-windows-gnu --release --locked

.PHONY: desktop-windows
desktop-windows: windows
	@mkdir -p $(DESKTOP_RESOURCES)/win32-x86-64
	cp target/x86_64-pc-windows-gnu/release/passport.dll $(DESKTOP_RESOURCES)/win32-x86-64/
	$(MAKE) desktop-jar OS_NAME=windows

.PHONY: desktop-jar
desktop-jar: desktop-bindings
	cd $(DESKTOP_DIR) && ./gradlew jar -PosName=$(OS_NAME)

STATICLIB_DIR := target/lib
HEADER := $(STATICLIB_DIR)/include/ooniprobe_userauth.h

LINUX_TRIPLE_x86_64  := x86_64-unknown-linux-gnu
LINUX_TRIPLE_aarch64 := aarch64-unknown-linux-gnu
LINUX_TRIPLE_arm     := arm-unknown-linux-gnueabihf
LINUX_TRIPLE_x86     := i686-unknown-linux-gnu

WINDOWS_TRIPLE_x86_64 := x86_64-pc-windows-gnu
WINDOWS_TRIPLE_x86    := i686-pc-windows-gnu

MACOS_TRIPLE_x86_64  := x86_64-apple-darwin
MACOS_TRIPLE_aarch64 := aarch64-apple-darwin

.PHONY: ffi-header
ffi-header:
	@mkdir -p $(STATICLIB_DIR)/include	
	$(CARGO) run -p cbindgen-gen --locked -- \
		--config $(CRATE)/cbindgen.toml \
		--lang c \
		--output $(HEADER) \
		$(CRATE)/src/capi.rs

staticlib-linux-%:
	rustup target add $(LINUX_TRIPLE_$*)
	$(CARGO) build -p $(CRATE) --target $(LINUX_TRIPLE_$*) --release --locked
	@mkdir -p $(STATICLIB_DIR)/linux/$*
	cp target/$(LINUX_TRIPLE_$*)/release/libpassport.a $(STATICLIB_DIR)/linux/$*/
	$(MAKE) ffi-header

staticlib-windows-%:
	rustup target add $(WINDOWS_TRIPLE_$*)
	$(CARGO) build -p $(CRATE) --target $(WINDOWS_TRIPLE_$*) --release --locked
	@mkdir -p $(STATICLIB_DIR)/windows/$*
	cp target/$(WINDOWS_TRIPLE_$*)/release/libpassport.a $(STATICLIB_DIR)/windows/$*/
	$(MAKE) ffi-header

staticlib-macos-%:
	rustup target add $(MACOS_TRIPLE_$*)
	$(CARGO) build -p $(CRATE) --target $(MACOS_TRIPLE_$*) --release --locked
	@mkdir -p $(STATICLIB_DIR)/macos/$*
	cp target/$(MACOS_TRIPLE_$*)/release/libpassport.a $(STATICLIB_DIR)/macos/$*/
	$(MAKE) ffi-header
