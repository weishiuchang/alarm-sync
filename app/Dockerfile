# Build image for the app: JDK 25, Android SDK (platform 37.2, build tools 37), Gradle 9.9.4, NDK r30,
# Rust 1.101.0 for arm64 Android, and cargo-ndk. Building the image accepts the Android SDK licence
# (sdkmanager --licenses). The build runs as the host user, so the SDK is made readable and the
# NDK's tools executable by all: the NDK ships clang executable by its owner only.
FROM eclipse-temurin:25-jdk
RUN apt-get update && apt-get install -y --no-install-recommends unzip curl gcc libc6-dev && rm -rf /var/lib/apt/lists/*
ENV ANDROID_HOME=/opt/android-sdk
RUN curl -fsSL -o /tmp/ct.zip https://dl.google.com/android/repository/commandlinetools-linux-17093898_latest.zip \
 && mkdir -p $ANDROID_HOME/cmdline-tools && unzip -q /tmp/ct.zip -d $ANDROID_HOME/cmdline-tools \
 && mv $ANDROID_HOME/cmdline-tools/cmdline-tools $ANDROID_HOME/cmdline-tools/latest && rm /tmp/ct.zip
RUN yes | $ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager --licenses > /dev/null \
 && $ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager "platforms;android-37.2" "build-tools;37.0.0" "platform-tools" \
    "ndk;30.0.16248370" \
 && chmod -R a+rX $ANDROID_HOME
ENV ANDROID_NDK_HOME=$ANDROID_HOME/ndk/30.0.16248370
RUN curl -fsSL -o /tmp/g.zip https://services.gradle.org/distributions/gradle-9.9.4-bin.zip \
 && unzip -q /tmp/g.zip -d /opt && rm /tmp/g.zip
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo
ENV PATH=/opt/cargo/bin:/opt/gradle-9.9.4/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.101.0 \
    --target aarch64-linux-android \
 && cargo install cargo-ndk --version 4.1.2 --locked \
 && rm -rf /opt/cargo/registry && chmod -R a+rwX /opt/cargo /opt/rustup
WORKDIR /src
