import org.jetbrains.kotlin.gradle.tasks.KotlinCompile

plugins {
    kotlin("jvm") version "1.9.22"
    id("org.jetbrains.dokka") version "1.9.10"
    application
    `maven-publish`
}

group = "com.example"
version = "1.0.0-SNAPSHOT"

val ktorVersion: String by project
val isCi = System.getenv("CI") != null

repositories {
    mavenCentral()
    maven { url = uri("https://jitpack.io") }
}

dependencies {
    implementation(kotlin("stdlib"))
    implementation("io.ktor:ktor-server-core:$ktorVersion")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.7.3")
    testImplementation(kotlin("test"))
    testImplementation("org.junit.jupiter:junit-jupiter:5.10.0")
}

tasks.test {
    useJUnitPlatform()
    maxParallelForks = if (isCi) 2 else Runtime.getRuntime().availableProcessors()
}

tasks.withType<KotlinCompile> {
    kotlinOptions {
        jvmTarget = "17"
        freeCompilerArgs += listOf("-Xjsr305=strict")
    }
}

application {
    mainClass.set("com.example.MainKt")
}

tasks.register("hello") {
    group = "custom"
    description = "Prints a greeting"
    doLast {
        println("Hello from ${project.name}")
    }
}

publishing {
    publications {
        create<MavenPublication>("maven") {
            from(components["java"])
        }
    }
}
