package io.github.eml3ss.vkfast;

import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.provider.MediaStore;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * Saves a finished download into the phone's shared music collection.
 *
 * On Android 10+ the file is inserted into MediaStore.Audio under
 * "Music/VK Fast", which needs no storage permission and makes the track
 * visible in the file manager and music players. Older releases fall back to
 * the app's own external Music folder (also permission-free).
 */
final class MusicSaver {
    private static final String FOLDER = "VK Fast";

    private MusicSaver() {
    }

    /** Returns the saved location for the UI, or null when nothing was saved. */
    static String save(Context context, String sourcePath, String displayName, String mimeType) {
        String name = safeName(displayName);
        if (name.isEmpty()) {
            name = "track.mp3";
        }
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                return Api29.save(context, sourcePath, name, mimeType);
            }
            return saveLegacy(context, sourcePath, name);
        } catch (Throwable error) {
            return null;
        }
    }

    private static String safeName(String displayName) {
        if (displayName == null) {
            return "";
        }
        return displayName.replace('/', ' ').replace('\\', ' ').replace('\0', ' ').trim();
    }

    private static void copy(String sourcePath, OutputStream out) throws Exception {
        byte[] buffer = new byte[256 * 1024];
        try (InputStream in = new FileInputStream(sourcePath)) {
            int read;
            while ((read = in.read(buffer)) > 0) {
                out.write(buffer, 0, read);
            }
            out.flush();
        }
    }

    /** Android 10+: MediaStore.Audio, visible to every app, no permission. */
    private static final class Api29 {
        static String save(Context context, String sourcePath, String name, String mimeType)
                throws Exception {
            ContentResolver resolver = context.getContentResolver();
            Uri collection = MediaStore.Audio.Media.getContentUri(
                    MediaStore.VOLUME_EXTERNAL_PRIMARY);
            ContentValues values = new ContentValues();
            values.put(MediaStore.Audio.Media.DISPLAY_NAME, name);
            values.put(MediaStore.Audio.Media.MIME_TYPE, mimeType);
            values.put(MediaStore.Audio.Media.RELATIVE_PATH,
                    Environment.DIRECTORY_MUSIC + "/" + FOLDER);
            values.put(MediaStore.Audio.Media.IS_PENDING, 1);
            Uri item = resolver.insert(collection, values);
            if (item == null) {
                return null;
            }
            try {
                OutputStream out = resolver.openOutputStream(item);
                if (out == null) {
                    throw new IllegalStateException("No output stream");
                }
                try (OutputStream stream = out) {
                    copy(sourcePath, stream);
                }
                ContentValues done = new ContentValues();
                done.put(MediaStore.Audio.Media.IS_PENDING, 0);
                resolver.update(item, done, null, null);
            } catch (Throwable error) {
                try {
                    resolver.delete(item, null, null);
                } catch (Throwable ignored) {
                }
                return null;
            }
            String actual = name;
            try (Cursor cursor = resolver.query(item,
                    new String[] { MediaStore.MediaColumns.DISPLAY_NAME },
                    null, null, null)) {
                if (cursor != null && cursor.moveToFirst()) {
                    String found = cursor.getString(0);
                    if (found != null && !found.isEmpty()) {
                        actual = found;
                    }
                }
            } catch (Throwable ignored) {
            }
            return Environment.DIRECTORY_MUSIC + "/" + FOLDER + "/" + actual;
        }
    }

    /** Android 8-9: the app's external Music folder, no permission needed. */
    private static String saveLegacy(Context context, String sourcePath, String name)
            throws Exception {
        File base = context.getExternalFilesDir(Environment.DIRECTORY_MUSIC);
        if (base == null) {
            base = new File(context.getFilesDir(), Environment.DIRECTORY_MUSIC);
        }
        File dir = new File(base, FOLDER);
        if (!dir.mkdirs() && !dir.isDirectory()) {
            return null;
        }
        String stem = name;
        String extension = "";
        int dot = name.lastIndexOf('.');
        if (dot > 0) {
            stem = name.substring(0, dot);
            extension = name.substring(dot);
        }
        for (int attempt = 1; attempt <= 999; attempt++) {
            String candidate = attempt == 1
                    ? name
                    : stem + " (" + attempt + ")" + extension;
            File file = new File(dir, candidate);
            if (!file.createNewFile()) {
                continue;
            }
            try (OutputStream out = new FileOutputStream(file)) {
                copy(sourcePath, out);
            } catch (Throwable error) {
                file.delete();
                return null;
            }
            return file.getAbsolutePath();
        }
        return null;
    }
}
