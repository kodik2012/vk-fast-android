package io.github.eml3ss.vkfast;

import android.app.NativeActivity;
import android.content.Intent;
import android.net.Uri;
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

    /** Opens a checked https link in the browser or the app handling it (VK). */
    public boolean openExternalUrl(String url) {
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
            startActivity(intent);
            return true;
        } catch (Exception error) {
            return false;
        }
    }

    /**
     * Saves a finished download into the shared music collection
     * ("Music/VK Fast") through {@link MusicSaver}; returns where it went,
     * or null when it could not be saved.
     */
    public String saveAudioTrack(String sourcePath, String displayName, String mimeType) {
        return MusicSaver.save(this, sourcePath, displayName, mimeType);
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
