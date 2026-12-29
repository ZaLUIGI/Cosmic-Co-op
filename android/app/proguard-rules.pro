# R8 keep rules for release builds. Everything here is reached by name from native code, so R8
# can't see the use.

# The launcher (libfaceship_front.so, android/front/src/java.rs) finds this class and its call().
-keep class jr.brian.faceship.host.LauncherHost { *; }

# SDL: libSDL3.so registers natives on, and calls back into, org.libsdl.app classes by name.
# fetch-sdl.sh takes only classes.jar from SDL's AAR, so the AAR's consumer rules (proguard.txt)
# never reach this build. Those rules keep a hand-picked member list; the whole package is kept
# instead so a method SDL's native side reaches but the list misses can't be stripped.
-keep class org.libsdl.app.** { *; }
-keep interface org.libsdl.app.** { *; }

# SDLActivity calls its subclasses' overrides (getLibraries, getMainSharedObject, getMainFunction,
# getArguments, loadLibraries...) and SDL's native side reaches the activity instance by name. All
# members kept so changes to how each loads its program stay covered.
-keep class jr.brian.faceship.ImmersiveActivity { *; }
-keep class jr.brian.faceship.HomeActivity { *; }
-keep class jr.brian.faceship.GameActivity { *; }
