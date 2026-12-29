# Build image for the probe app: JDK 21, Android SDK (platform 37, build tools 37), Gradle 9.6.1.
# Building the image accepts the Android SDK licence (sdkmanager --licenses).
FROM eclipse-temurin:21-jdk
RUN apt-get update && apt-get install -y --no-install-recommends unzip curl && rm -rf /var/lib/apt/lists/*
ENV ANDROID_HOME=/opt/android-sdk
RUN curl -fsSL -o /tmp/ct.zip https://dl.google.com/android/repository/commandlinetools-linux-17093898_latest.zip \
 && mkdir -p $ANDROID_HOME/cmdline-tools && unzip -q /tmp/ct.zip -d $ANDROID_HOME/cmdline-tools \
 && mv $ANDROID_HOME/cmdline-tools/cmdline-tools $ANDROID_HOME/cmdline-tools/latest && rm /tmp/ct.zip
RUN yes | $ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager --licenses > /dev/null \
 && $ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager "platforms;android-37.0" "build-tools;37.0.0" "platform-tools"
RUN curl -fsSL -o /tmp/g.zip https://services.gradle.org/distributions/gradle-9.6.1-bin.zip \
 && unzip -q /tmp/g.zip -d /opt && rm /tmp/g.zip
ENV PATH=/opt/gradle-9.6.1/bin:$PATH
WORKDIR /src
