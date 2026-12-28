package io.github.eml3ss.vkfast;

import android.app.NativeActivity;
import android.os.Bundle;

/**
 * The launcher activity. Everything visual and the audio pipeline live in
 * libmain.so (Rust); subclassing NativeActivity only lets the app shut the
 * media playback service down when the activity is really destroyed
 * (Back, task removal, process teardown), not on the pause that happens when
 * the screen turns off or the app goes to the background.
 */
public class VkFastActivity extends NativeActivity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        try {
            MediaPlaybackService.shutdown(this);
        } catch (Throwable ignored) {
            // The service is best-effort cleanup; never crash activity teardown.
        }
    }
}
