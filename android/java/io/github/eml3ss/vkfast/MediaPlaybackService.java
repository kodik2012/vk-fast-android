package io.github.eml3ss.vkfast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.Log;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * Foreground media playback service for VK Fast.
 *
 * Rust owns playback and the queue; this service owns only the system side:
 * a mediaPlayback foreground service with a MediaStyle notification, a
 * framework MediaSession (lock screen, media buttons, headset/Bluetooth
 * controls), audio focus and a partial wake lock while playing. Transport
 * commands go to Rust through {@link #nativeOnMediaCommand(int, long)}; Rust
 * publishes the current track and position through {@link #publishState}.
 * No AndroidX dependencies are used.
 */
public class MediaPlaybackService extends Service {
    static {
        // NativeActivity dlopen()s libmain.so without associating it with the
        // app class loader, so JNI could not resolve nativeOnMediaCommand.
        // Loading the same library here registers the existing handle with
        // this class's loader; dlopen() refcounts it and no code runs twice.
        System.loadLibrary("main");
    }

    private static final String TAG = "VkFastMedia";

    static final int STATUS_STOPPED = 0;
    static final int STATUS_PAUSED = 1;
    static final int STATUS_PLAYING = 2;

    static final int CMD_PLAY = 1;
    static final int CMD_PAUSE = 2;
    static final int CMD_TOGGLE = 3;
    static final int CMD_NEXT = 4;
    static final int CMD_PREVIOUS = 5;
    static final int CMD_STOP = 6;
    static final int CMD_SEEK_TO = 7;

    private static final String ACTION_PLAY = "io.github.eml3ss.vkfast.action.PLAY";
    private static final String ACTION_PAUSE = "io.github.eml3ss.vkfast.action.PAUSE";
    private static final String ACTION_NEXT = "io.github.eml3ss.vkfast.action.NEXT";
    private static final String ACTION_PREVIOUS = "io.github.eml3ss.vkfast.action.PREVIOUS";
    private static final String ACTION_STOP = "io.github.eml3ss.vkfast.action.STOP";

    private static final String CHANNEL_ID = "vkfast_playback";
    private static final int NOTIFICATION_ID = 0x564b46;

    private static final int ART_MAX_SIDE = 384;
    private static final int MAX_ART_BYTES = 8 * 1024 * 1024;

    private static final Handler MAIN = new Handler(Looper.getMainLooper());
    private static final Object LOCK = new Object();

    // Latest snapshot published by Rust (guarded by LOCK).
    private static int sStatus = STATUS_STOPPED;
    private static String sTitle = "";
    private static String sArtist = "";
    private static String sAlbum = "";
    private static String sCoverUrl = null;
    private static long sDurationMs = 0;
    private static long sPositionMs = 0;
    private static long sPositionAt = 0;

    private static boolean sStartRequested = false;
    private static MediaPlaybackService sInstance = null;

    private NotificationManager notificationManager;
    private AudioManager audioManager;
    private PowerManager.WakeLock wakeLock;
    private MediaSession session;
    private boolean foregroundStarted = false;

    // Main-thread-only state.
    private boolean hasFocus = false;
    private boolean pausedByFocus = false;
    private boolean resumeOnFocusGain = false;
    private AudioFocusRequest focusRequest;
    private String lastMetaKey = "";
    private boolean lastPlaying = false;
    private Bitmap lastArt = null;
    private String artRequestedUrl = null;
    private String artFailedUrl = null;
    private final Map<String, Bitmap> artCache =
            new LinkedHashMap<String, Bitmap>(8, 0.75f, true) {
                @Override
                protected boolean removeEldestEntry(Map.Entry<String, Bitmap> eldest) {
                    return size() > 6;
                }
            };

    /** Implemented in android/entry (Rust). */
    private static native void nativeOnMediaCommand(int code, long positionMs);

    private final MediaSession.Callback sessionCallback = new MediaSession.Callback() {
        @Override
        public void onPlay() {
            resumeOnFocusGain = false;
            pausedByFocus = false;
            sendCommand(CMD_PLAY, 0);
        }

        @Override
        public void onPause() {
            resumeOnFocusGain = false;
            pausedByFocus = false;
            sendCommand(CMD_PAUSE, 0);
        }

        @Override
        public void onSkipToNext() {
            sendCommand(CMD_NEXT, 0);
        }

        @Override
        public void onSkipToPrevious() {
            sendCommand(CMD_PREVIOUS, 0);
        }

        @Override
        public void onStop() {
            resumeOnFocusGain = false;
            pausedByFocus = false;
            sendCommand(CMD_STOP, 0);
        }

        @Override
        public void onSeekTo(long pos) {
            sendCommand(CMD_SEEK_TO, Math.max(0L, pos));
        }
    };

    private final AudioManager.OnAudioFocusChangeListener focusListener =
            new AudioManager.OnAudioFocusChangeListener() {
                @Override
                public void onAudioFocusChange(final int focusChange) {
                    MAIN.post(new Runnable() {
                        @Override
                        public void run() {
                            handleFocusChange(focusChange);
                        }
                    });
                }
            };

    private static void sendCommand(int code, long positionMs) {
        try {
            nativeOnMediaCommand(code, positionMs);
        } catch (Throwable error) {
            Log.w(TAG, "media command failed", error);
        }
    }

    /**
     * Called from Rust on the native UI thread. The first active update while
     * the activity is in the foreground starts the foreground service; later
     * updates (including paused ones) just refresh the notification/session.
     */
    public static void publishState(
            Context context,
            int status,
            String title,
            String artist,
            String album,
            String coverUrl,
            long durationMs,
            long positionMs) {
        Context app = context.getApplicationContext();
        if (app == null) {
            app = context;
        }
        synchronized (LOCK) {
            sStatus = status;
            sTitle = title == null ? "" : title;
            sArtist = artist == null ? "" : artist;
            sAlbum = album == null ? "" : album;
            sCoverUrl = (coverUrl == null || coverUrl.isEmpty()) ? null : coverUrl;
            sDurationMs = Math.max(0L, durationMs);
            sPositionMs = Math.max(0L, positionMs);
            sPositionAt = SystemClock.elapsedRealtime();
        }
        if (status != STATUS_STOPPED) {
            boolean start;
            synchronized (LOCK) {
                start = !sStartRequested;
                if (start) {
                    sStartRequested = true;
                }
            }
            if (start) {
                try {
                    app.startForegroundService(
                            new Intent(app, MediaPlaybackService.class));
                } catch (RuntimeException error) {
                    // Android 12+ forbids background FGS starts. Playback is
                    // started from the foreground activity, so this is only a
                    // transitional race; the next update retries.
                    synchronized (LOCK) {
                        sStartRequested = false;
                    }
                    Log.w(TAG, "startForegroundService failed", error);
                }
            }
        }
        MAIN.post(new Runnable() {
            @Override
            public void run() {
                applyState();
            }
        });
    }

    /** Activity teardown: drop the notification and stop the service. */
    public static void shutdown(Context context) {
        synchronized (LOCK) {
            sStatus = STATUS_STOPPED;
        }
        MAIN.post(new Runnable() {
            @Override
            public void run() {
                applyState();
            }
        });
    }

    private static void applyState() {
        MediaPlaybackService service;
        int status;
        synchronized (LOCK) {
            service = sInstance;
            status = sStatus;
        }
        if (status == STATUS_STOPPED) {
            if (service != null) {
                service.stopPlaybackForeground();
            }
            return;
        }
        if (service != null) {
            service.updateNotificationAndSession();
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        synchronized (LOCK) {
            sInstance = this;
        }
        notificationManager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        audioManager = (AudioManager) getSystemService(AUDIO_SERVICE);
        PowerManager powerManager = (PowerManager) getSystemService(POWER_SERVICE);
        if (powerManager != null) {
            wakeLock = powerManager.newWakeLock(
                    PowerManager.PARTIAL_WAKE_LOCK, "VK Fast:playback");
            wakeLock.setReferenceCounted(false);
        }
        createChannel();
        session = new MediaSession(this, "VKFast");
        session.setFlags(MediaSession.FLAG_HANDLES_MEDIA_BUTTONS
                | MediaSession.FLAG_HANDLES_TRANSPORT_CONTROLS);
        session.setCallback(sessionCallback, MAIN);
        session.setActive(true);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null) {
            String action = intent.getAction();
            if (ACTION_PLAY.equals(action)) {
                resumeOnFocusGain = false;
                pausedByFocus = false;
                sendCommand(CMD_PLAY, 0);
            } else if (ACTION_PAUSE.equals(action)) {
                resumeOnFocusGain = false;
                pausedByFocus = false;
                sendCommand(CMD_PAUSE, 0);
            } else if (ACTION_NEXT.equals(action)) {
                sendCommand(CMD_NEXT, 0);
            } else if (ACTION_PREVIOUS.equals(action)) {
                sendCommand(CMD_PREVIOUS, 0);
            } else if (ACTION_STOP.equals(action)) {
                resumeOnFocusGain = false;
                pausedByFocus = false;
                sendCommand(CMD_STOP, 0);
            }
        }
        // Also satisfies the startForegroundService() 5-second contract for
        // the plain start intent and keeps the notification fresh.
        applyState();
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        // Swiping the app from recents destroys the native activity and its
        // playback; ask Rust to stop and make sure no stale controls remain.
        sendCommand(CMD_STOP, 0);
        MAIN.postDelayed(new Runnable() {
            @Override
            public void run() {
                if (sInstance != null) {
                    synchronized (LOCK) {
                        sStatus = STATUS_STOPPED;
                    }
                    applyState();
                }
            }
        }, 1500);
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onDestroy() {
        releaseWakeLock();
        abandonFocus();
        if (session != null) {
            try {
                session.setCallback(null);
                session.setActive(false);
                session.release();
            } catch (RuntimeException ignored) {
            }
            session = null;
        }
        foregroundStarted = false;
        artCache.clear();
        lastArt = null;
        synchronized (LOCK) {
            sInstance = null;
            sStartRequested = false;
        }
        super.onDestroy();
    }

    private void createChannel() {
        if (notificationManager == null) {
            return;
        }
        NotificationChannel channel = new NotificationChannel(
                CHANNEL_ID, "Воспроизведение", NotificationManager.IMPORTANCE_LOW);
        channel.setDescription("Управление воспроизведением VK Fast");
        channel.setShowBadge(false);
        channel.setSound(null, null);
        channel.enableVibration(false);
        channel.enableLights(false);
        channel.setLockscreenVisibility(Notification.VISIBILITY_PUBLIC);
        notificationManager.createNotificationChannel(channel);
    }

    private void updateNotificationAndSession() {
        int status;
        String title;
        String artist;
        String album;
        String coverUrl;
        long durationMs;
        long positionMs;
        long positionAt;
        synchronized (LOCK) {
            status = sStatus;
            title = sTitle;
            artist = sArtist;
            album = sAlbum;
            coverUrl = sCoverUrl;
            durationMs = sDurationMs;
            positionMs = sPositionMs;
            positionAt = sPositionAt;
        }
        if (status == STATUS_STOPPED) {
            stopPlaybackForeground();
            return;
        }
        boolean playing = status == STATUS_PLAYING;
        if (playing) {
            if (!pausedByFocus) {
                resumeOnFocusGain = false;
                requestFocusIfNeeded();
            }
            updateWakeLock(true);
        } else {
            if (pausedByFocus) {
                pausedByFocus = false;
            } else {
                resumeOnFocusGain = false;
                abandonFocus();
            }
            updateWakeLock(false);
        }

        long now = SystemClock.elapsedRealtime();
        long position = positionMs + (playing ? Math.max(0L, now - positionAt) : 0L);
        if (durationMs > 0 && position > durationMs) {
            position = durationMs;
        }
        if (session != null) {
            long actions = PlaybackState.ACTION_PLAY
                    | PlaybackState.ACTION_PAUSE
                    | PlaybackState.ACTION_PLAY_PAUSE
                    | PlaybackState.ACTION_SKIP_TO_NEXT
                    | PlaybackState.ACTION_SKIP_TO_PREVIOUS
                    | PlaybackState.ACTION_STOP
                    | PlaybackState.ACTION_SEEK_TO;
            PlaybackState state = new PlaybackState.Builder()
                    .setActions(actions)
                    .setState(
                            playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                            position,
                            playing ? 1.0f : 0.0f,
                            now)
                    .setBufferedPosition(Math.max(0L, durationMs))
                    .build();
            try {
                session.setPlaybackState(state);
            } catch (RuntimeException error) {
                Log.w(TAG, "setPlaybackState failed", error);
            }
        }

        Bitmap art = resolveArt(coverUrl);
        boolean artChanged = art != lastArt;
        String metaKey = title + "\n" + artist + "\n" + album + "\n"
                + (coverUrl == null ? "" : coverUrl);
        boolean metaChanged = !metaKey.equals(lastMetaKey);
        if ((metaChanged || artChanged) && session != null) {
            MediaMetadata.Builder builder = new MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs);
            if (!album.isEmpty()) {
                builder.putString(MediaMetadata.METADATA_KEY_ALBUM, album);
            }
            if (art != null) {
                builder.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art);
            }
            try {
                session.setMetadata(builder.build());
            } catch (RuntimeException error) {
                Log.w(TAG, "setMetadata failed", error);
            }
            lastMetaKey = metaKey;
        }
        boolean changed = metaChanged || artChanged || playing != lastPlaying || !foregroundStarted;
        lastPlaying = playing;
        lastArt = art;
        if (changed) {
            Notification notification = buildNotification(title, artist, album, playing, art);
            if (!foregroundStarted) {
                foregroundStarted = true;
                if (Build.VERSION.SDK_INT >= 29) {
                    startForeground(NOTIFICATION_ID, notification,
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
                } else {
                    startForeground(NOTIFICATION_ID, notification);
                }
            } else if (notificationManager != null) {
                notificationManager.notify(NOTIFICATION_ID, notification);
            }
        }
    }

    private Notification buildNotification(
            String title, String artist, String album, boolean playing, Bitmap art) {
        Notification.Action previous = new Notification.Action.Builder(
                Icon.createWithResource(this, R.drawable.ic_prev),
                "Предыдущий трек",
                actionIntent(ACTION_PREVIOUS)).build();
        Notification.Action playPause = new Notification.Action.Builder(
                Icon.createWithResource(this, playing ? R.drawable.ic_pause : R.drawable.ic_play),
                playing ? "Пауза" : "Воспроизвести",
                actionIntent(playing ? ACTION_PAUSE : ACTION_PLAY)).build();
        Notification.Action next = new Notification.Action.Builder(
                Icon.createWithResource(this, R.drawable.ic_next),
                "Следующий трек",
                actionIntent(ACTION_NEXT)).build();
        Notification.Action stop = new Notification.Action.Builder(
                Icon.createWithResource(this, R.drawable.ic_stop),
                "Остановить",
                actionIntent(ACTION_STOP)).build();

        String text = artist.isEmpty() ? "VK Fast" : artist;
        Notification.Builder builder = new Notification.Builder(this, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_stat_vkfast)
                .setContentTitle(title.isEmpty() ? "VK Fast" : title)
                .setContentText(text)
                .setContentIntent(openAppIntent())
                .setDeleteIntent(actionIntent(ACTION_STOP))
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setOnlyAlertOnce(true)
                .setShowWhen(false)
                .setOngoing(playing)
                .setCategory(Notification.CATEGORY_TRANSPORT)
                .addAction(previous)
                .addAction(playPause)
                .addAction(next)
                .addAction(stop)
                .setStyle(new Notification.MediaStyle()
                        .setMediaSession(session == null ? null : session.getSessionToken())
                        .setShowActionsInCompactView(0, 1, 2));
        if (!album.isEmpty()) {
            builder.setSubText(album);
        }
        if (art != null) {
            builder.setLargeIcon(art);
        }
        return builder.build();
    }

    private PendingIntent actionIntent(String action) {
        Intent intent = new Intent(this, MediaPlaybackService.class).setAction(action);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE;
        return PendingIntent.getService(this, action.hashCode(), intent, flags);
    }

    private PendingIntent openAppIntent() {
        Intent intent = new Intent(this, VkFastActivity.class);
        intent.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE;
        return PendingIntent.getActivity(this, 0, intent, flags);
    }

    private void stopPlaybackForeground() {
        releaseWakeLock();
        abandonFocus();
        resumeOnFocusGain = false;
        pausedByFocus = false;
        if (session != null) {
            try {
                session.setPlaybackState(new PlaybackState.Builder()
                        .setState(PlaybackState.STATE_STOPPED, 0L, 0.0f)
                        .build());
                session.setMetadata(null);
            } catch (RuntimeException ignored) {
            }
        }
        if (foregroundStarted) {
            foregroundStarted = false;
            stopForeground(STOP_FOREGROUND_REMOVE);
        }
        lastMetaKey = "";
        lastPlaying = false;
        lastArt = null;
        artRequestedUrl = null;
        artFailedUrl = null;
        artCache.clear();
        synchronized (LOCK) {
            sStartRequested = false;
        }
        stopSelf();
    }

    private void updateWakeLock(boolean playing) {
        if (wakeLock == null) {
            return;
        }
        try {
            if (playing && !wakeLock.isHeld()) {
                wakeLock.acquire();
            } else if (!playing && wakeLock.isHeld()) {
                wakeLock.release();
            }
        } catch (RuntimeException error) {
            Log.w(TAG, "wake lock update failed", error);
        }
    }

    private void releaseWakeLock() {
        if (wakeLock != null) {
            try {
                if (wakeLock.isHeld()) {
                    wakeLock.release();
                }
            } catch (RuntimeException ignored) {
            }
        }
    }

    private void requestFocusIfNeeded() {
        if (hasFocus || audioManager == null) {
            return;
        }
        if (focusRequest == null) {
            AudioAttributes attributes = new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build();
            focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                    .setAudioAttributes(attributes)
                    .setAcceptsDelayedFocusGain(false)
                    .setWillPauseWhenDucked(false)
                    .setOnAudioFocusChangeListener(focusListener, MAIN)
                    .build();
        }
        try {
            int result = audioManager.requestAudioFocus(focusRequest);
            hasFocus = result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
        } catch (RuntimeException error) {
            Log.w(TAG, "audio focus request failed", error);
            hasFocus = false;
        }
    }

    private void abandonFocus() {
        if (audioManager != null && focusRequest != null && hasFocus) {
            try {
                audioManager.abandonAudioFocusRequest(focusRequest);
            } catch (RuntimeException ignored) {
            }
        }
        hasFocus = false;
    }

    private void handleFocusChange(int focusChange) {
        if (session == null) {
            return;
        }
        int status;
        synchronized (LOCK) {
            status = sStatus;
        }
        if (status == STATUS_STOPPED) {
            return;
        }
        switch (focusChange) {
            case AudioManager.AUDIOFOCUS_LOSS:
                hasFocus = false;
                resumeOnFocusGain = false;
                pausedByFocus = false;
                if (status == STATUS_PLAYING || status == STATUS_PAUSED) {
                    sendCommand(CMD_PAUSE, 0);
                }
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT:
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK:
                hasFocus = false;
                if (status == STATUS_PLAYING) {
                    resumeOnFocusGain = true;
                    pausedByFocus = true;
                    sendCommand(CMD_PAUSE, 0);
                }
                break;
            case AudioManager.AUDIOFOCUS_GAIN:
                hasFocus = true;
                boolean resume = resumeOnFocusGain;
                resumeOnFocusGain = false;
                pausedByFocus = false;
                if (resume && status == STATUS_PAUSED) {
                    sendCommand(CMD_PLAY, 0);
                }
                break;
            default:
                break;
        }
    }

    private Bitmap resolveArt(String url) {
        if (url == null || url.isEmpty()) {
            artRequestedUrl = null;
            artFailedUrl = null;
            return null;
        }
        Bitmap cached = artCache.get(url);
        if (cached != null) {
            return cached;
        }
        if (url.equals(artFailedUrl)) {
            return null;
        }
        if (!url.equals(artRequestedUrl)) {
            artRequestedUrl = url;
            Thread loader = new Thread(new ArtLoader(url), "vkfast-art");
            loader.setDaemon(true);
            loader.start();
        }
        return null;
    }

    private boolean isCurrentCover(String url) {
        synchronized (LOCK) {
            return url.equals(sCoverUrl);
        }
    }

    private final class ArtLoader implements Runnable {
        private final String url;

        ArtLoader(String url) {
            this.url = url;
        }

        @Override
        public void run() {
            final Bitmap bitmap = downloadArt(url);
            MAIN.post(new Runnable() {
                @Override
                public void run() {
                    MediaPlaybackService service = sInstance;
                    if (service == null) {
                        return;
                    }
                    if (bitmap != null) {
                        service.artCache.put(url, bitmap);
                    } else if (url.equals(service.artRequestedUrl)) {
                        service.artFailedUrl = url;
                    }
                    if (url.equals(service.artRequestedUrl) && service.isCurrentCover(url)) {
                        service.updateNotificationAndSession();
                    }
                }
            });
        }
    }

    private static Bitmap downloadArt(String urlString) {
        HttpURLConnection connection = null;
        try {
            URL url = new URL(urlString);
            String protocol = url.getProtocol();
            if (!"https".equalsIgnoreCase(protocol) && !"http".equalsIgnoreCase(protocol)) {
                return null;
            }
            connection = (HttpURLConnection) url.openConnection();
            connection.setConnectTimeout(8000);
            connection.setReadTimeout(10000);
            connection.setInstanceFollowRedirects(true);
            connection.setRequestProperty("User-Agent", "VK Fast Android");
            if (connection.getResponseCode() != HttpURLConnection.HTTP_OK) {
                return null;
            }
            ByteArrayOutputStream buffer = new ByteArrayOutputStream();
            InputStream input = connection.getInputStream();
            try {
                byte[] chunk = new byte[16384];
                int read;
                int total = 0;
                while ((read = input.read(chunk)) != -1) {
                    total += read;
                    if (total > MAX_ART_BYTES) {
                        return null;
                    }
                    buffer.write(chunk, 0, read);
                }
            } finally {
                input.close();
            }
            byte[] data = buffer.toByteArray();
            BitmapFactory.Options bounds = new BitmapFactory.Options();
            bounds.inJustDecodeBounds = true;
            BitmapFactory.decodeByteArray(data, 0, data.length, bounds);
            if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
                return null;
            }
            int sample = 1;
            while ((bounds.outWidth / sample) > ART_MAX_SIDE * 2
                    || (bounds.outHeight / sample) > ART_MAX_SIDE * 2) {
                sample *= 2;
            }
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inSampleSize = sample;
            options.inPreferredConfig = Bitmap.Config.ARGB_8888;
            Bitmap decoded = BitmapFactory.decodeByteArray(data, 0, data.length, options);
            if (decoded == null) {
                return null;
            }
            int width = decoded.getWidth();
            int height = decoded.getHeight();
            int maxSide = Math.max(width, height);
            if (maxSide > ART_MAX_SIDE) {
                float scale = (float) ART_MAX_SIDE / (float) maxSide;
                int targetWidth = Math.max(1, Math.round(width * scale));
                int targetHeight = Math.max(1, Math.round(height * scale));
                Bitmap scaled = Bitmap.createScaledBitmap(
                        decoded, targetWidth, targetHeight, true);
                if (scaled != decoded) {
                    decoded.recycle();
                }
                decoded = scaled;
            }
            return decoded;
        } catch (Throwable ignored) {
            return null;
        } finally {
            if (connection != null) {
                try {
                    connection.disconnect();
                } catch (RuntimeException ignored) {
                }
            }
        }
    }
}
