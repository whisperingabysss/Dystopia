package dev.whisperingabysss.dystopia;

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
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.os.PowerManager;

public class MediaPlaybackService extends Service {
    static {
        try {
            System.loadLibrary("c++_shared");
        } catch (UnsatisfiedLinkError ignored) {
        }
        try {
            System.loadLibrary("dystopia");
        } catch (UnsatisfiedLinkError ignored) {
        }
    }

    private static final String CHANNEL_ID = "dystopia_playback";
    private static final int NOTIF_ID = 4242;

    private static final String ACT_PLAY_PAUSE = "dev.whisperingabysss.dystopia.PLAY_PAUSE";
    private static final String ACT_NEXT = "dev.whisperingabysss.dystopia.NEXT";
    private static final String ACT_PREV = "dev.whisperingabysss.dystopia.PREV";
    private static final String ACT_SHUFFLE = "dev.whisperingabysss.dystopia.SHUFFLE";
    private static final String ACT_REPEAT = "dev.whisperingabysss.dystopia.REPEAT";
    private static final String ACT_UPDATE = "dev.whisperingabysss.dystopia.UPDATE";

    // Native command codes matching src/audio.rs dispatch_external_cmd
    private static final int CMD_PLAY = 1;
    private static final int CMD_PAUSE = 2;
    private static final int CMD_TOGGLE = 3;
    private static final int CMD_NEXT = 4;
    private static final int CMD_PREV = 5;
    private static final int CMD_SEEK = 6;
    private static final int CMD_SHUFFLE = 7;
    private static final int CMD_REPEAT = 8;

    private static final Object STATE_LOCK = new Object();
    private static String sTitle = "Dystopia";
    private static String sArtist = "";
    private static String sAlbum = "";
    private static long sDurationMs = 0;
    private static Bitmap sCover = null;
    private static boolean sPlaying = false;
    private static long sPositionMs = 0;
    private static boolean sShuffle = false;
    private static int sRepeatMode = 1; // 0=Off, 1=All, 2=One

    private static volatile MediaPlaybackService sInstance = null;

    private MediaSession mediaSession;
    private PowerManager.WakeLock wakeLock;
    private boolean foregroundStarted = false;

    public static native void nativeOnMediaCommand(int cmd, long arg);

    public static void updateTrackFromNative(
            String title,
            String artist,
            String album,
            long durationMs,
            byte[] coverBytes,
            boolean playing,
            long positionMs,
            boolean shuffle,
            int repeatMode) {
        Bitmap bmp = null;
        if (coverBytes != null && coverBytes.length > 0) {
            try {
                BitmapFactory.Options opts = new BitmapFactory.Options();
                opts.inPreferredConfig = Bitmap.Config.ARGB_8888;
                Bitmap decoded = BitmapFactory.decodeByteArray(coverBytes, 0, coverBytes.length, opts);
                if (decoded != null) {
                    int maxDim = 512;
                    if (decoded.getWidth() > maxDim || decoded.getHeight() > maxDim) {
                        float scale = (float) maxDim / Math.max(decoded.getWidth(), decoded.getHeight());
                        bmp = Bitmap.createScaledBitmap(
                                decoded,
                                Math.max(1, Math.round(decoded.getWidth() * scale)),
                                Math.max(1, Math.round(decoded.getHeight() * scale)),
                                true);
                        decoded.recycle();
                    } else {
                        bmp = decoded;
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        synchronized (STATE_LOCK) {
            sTitle = (title != null && !title.isEmpty()) ? title : "Dystopia";
            sArtist = (artist != null) ? artist : "";
            sAlbum = (album != null) ? album : "";
            sDurationMs = Math.max(0L, durationMs);
            sCover = bmp;
            sPlaying = playing;
            sPositionMs = Math.max(0L, positionMs);
            sShuffle = shuffle;
            sRepeatMode = repeatMode;
        }
        ensureStartedAndRefresh();
    }

    public static void updatePlaybackFromNative(
            boolean playing,
            long positionMs,
            boolean shuffle,
            int repeatMode) {
        synchronized (STATE_LOCK) {
            sPlaying = playing;
            sPositionMs = Math.max(0L, positionMs);
            sShuffle = shuffle;
            sRepeatMode = repeatMode;
        }
        ensureStartedAndRefresh();
    }

    private static void ensureStartedAndRefresh() {
        MediaPlaybackService inst = sInstance;
        if (inst != null) {
            inst.refreshSessionAndNotification();
            return;
        }
        Context ctx = MainActivity.appContext;
        if (ctx == null) {
            return;
        }
        try {
            Intent intent = new Intent(ctx, MediaPlaybackService.class);
            intent.setAction(ACT_UPDATE);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                ctx.startForegroundService(intent);
            } else {
                ctx.startService(intent);
            }
        } catch (Throwable ignored) {
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        sInstance = this;
        createNotificationChannel();

        PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
        if (pm != null) {
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Dystopia::AudioPlayback");
            wakeLock.setReferenceCounted(false);
        }

        mediaSession = new MediaSession(this, "DystopiaMediaSession");
        mediaSession.setFlags(
                MediaSession.FLAG_HANDLES_MEDIA_BUTTONS
                        | MediaSession.FLAG_HANDLES_TRANSPORT_CONTROLS);
        mediaSession.setCallback(new MediaSession.Callback() {
            @Override
            public void onPlay() {
                dispatchSafe(CMD_PLAY, 0);
            }

            @Override
            public void onPause() {
                dispatchSafe(CMD_PAUSE, 0);
            }

            @Override
            public void onStop() {
                dispatchSafe(CMD_PAUSE, 0);
            }

            @Override
            public void onSkipToNext() {
                dispatchSafe(CMD_NEXT, 0);
            }

            @Override
            public void onSkipToPrevious() {
                dispatchSafe(CMD_PREV, 0);
            }

            @Override
            public void onSeekTo(long pos) {
                dispatchSafe(CMD_SEEK, pos);
            }

            @Override
            public void onCustomAction(String action, Bundle extras) {
                if (ACT_SHUFFLE.equals(action)) {
                    dispatchSafe(CMD_SHUFFLE, 0);
                } else if (ACT_REPEAT.equals(action)) {
                    dispatchSafe(CMD_REPEAT, 0);
                }
            }
        });
        mediaSession.setActive(true);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent != null ? intent.getAction() : null;
        if (ACT_PLAY_PAUSE.equals(action)) {
            dispatchSafe(CMD_TOGGLE, 0);
        } else if (ACT_NEXT.equals(action)) {
            dispatchSafe(CMD_NEXT, 0);
        } else if (ACT_PREV.equals(action)) {
            dispatchSafe(CMD_PREV, 0);
        } else if (ACT_SHUFFLE.equals(action)) {
            dispatchSafe(CMD_SHUFFLE, 0);
        } else if (ACT_REPEAT.equals(action)) {
            dispatchSafe(CMD_REPEAT, 0);
        }
        refreshSessionAndNotification();
        return START_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        // Keep playing if music is active; stop cleanly if paused
        boolean playing;
        synchronized (STATE_LOCK) {
            playing = sPlaying;
        }
        if (!playing) {
            stopSelf();
        }
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public void onDestroy() {
        sInstance = null;
        if (wakeLock != null && wakeLock.isHeld()) {
            try {
                wakeLock.release();
            } catch (Throwable ignored) {
            }
        }
        if (mediaSession != null) {
            mediaSession.setActive(false);
            mediaSession.release();
            mediaSession = null;
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private void dispatchSafe(int cmd, long arg) {
        try {
            nativeOnMediaCommand(cmd, arg);
        } catch (Throwable ignored) {
        }
    }

    private void createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel ch = new NotificationChannel(
                    CHANNEL_ID,
                    "Dystopia Playback",
                    NotificationManager.IMPORTANCE_LOW);
            ch.setDescription("Now playing controls and HyperOS media pill");
            ch.setShowBadge(false);
            ch.setLockscreenVisibility(Notification.VISIBILITY_PUBLIC);
            NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            if (nm != null) {
                nm.createNotificationChannel(ch);
            }
        }
    }

    private PendingIntent actionIntent(String action, int reqCode) {
        Intent i = new Intent(this, MediaPlaybackService.class);
        i.setAction(action);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        }
        return PendingIntent.getService(this, reqCode, i, flags);
    }

    private void refreshSessionAndNotification() {
        if (mediaSession == null) {
            return;
        }
        String title;
        String artist;
        String album;
        long durationMs;
        Bitmap cover;
        boolean playing;
        long positionMs;
        boolean shuffle;
        int repeatMode;

        synchronized (STATE_LOCK) {
            title = sTitle;
            artist = sArtist;
            album = sAlbum;
            durationMs = sDurationMs;
            cover = sCover;
            playing = sPlaying;
            positionMs = sPositionMs;
            shuffle = sShuffle;
            repeatMode = sRepeatMode;
        }

        // Hold partial wake lock while playing so background track auto-advance never stalls
        if (wakeLock != null) {
            try {
                if (playing && !wakeLock.isHeld()) {
                    wakeLock.acquire(10 * 60 * 60 * 1000L);
                } else if (!playing && wakeLock.isHeld()) {
                    wakeLock.release();
                }
            } catch (Throwable ignored) {
            }
        }

        MediaMetadata.Builder meta = new MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                .putString(MediaMetadata.METADATA_KEY_ALBUM, album)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs);
        if (cover != null && !cover.isRecycled()) {
            meta.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, cover);
        }
        mediaSession.setMetadata(meta.build());

        int shuffleIcon = shuffle ? R.drawable.ic_shuffle_on : R.drawable.ic_shuffle_off;
        String shuffleLabel = shuffle ? "Shuffle On" : "Shuffle Off";

        int repeatIcon;
        String repeatLabel;
        if (repeatMode == 2) {
            repeatIcon = R.drawable.ic_repeat_one;
            repeatLabel = "Repeat One";
        } else if (repeatMode == 1) {
            repeatIcon = R.drawable.ic_repeat_all;
            repeatLabel = "Repeat All";
        } else {
            repeatIcon = R.drawable.ic_repeat_off;
            repeatLabel = "Repeat Off";
        }

        long actions = PlaybackState.ACTION_PLAY
                | PlaybackState.ACTION_PAUSE
                | PlaybackState.ACTION_PLAY_PAUSE
                | PlaybackState.ACTION_SKIP_TO_NEXT
                | PlaybackState.ACTION_SKIP_TO_PREVIOUS
                | PlaybackState.ACTION_SEEK_TO
                | PlaybackState.ACTION_STOP;

        PlaybackState.Builder pb = new PlaybackState.Builder()
                .setActions(actions)
                .setState(
                        playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                        positionMs,
                        playing ? 1.0f : 0.0f)
                .addCustomAction(new PlaybackState.CustomAction.Builder(
                        ACT_SHUFFLE, shuffleLabel, shuffleIcon).build())
                .addCustomAction(new PlaybackState.CustomAction.Builder(
                        ACT_REPEAT, repeatLabel, repeatIcon).build());
        mediaSession.setPlaybackState(pb.build());
        mediaSession.setActive(true);

        Intent openIntent = new Intent(this, MainActivity.class);
        openIntent.setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        int piFlags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            piFlags |= PendingIntent.FLAG_IMMUTABLE;
        }
        PendingIntent contentPi = PendingIntent.getActivity(this, 0, openIntent, piFlags);

        Notification.Builder nb = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);

        nb.setSmallIcon(R.drawable.ic_stat_dystopia)
                .setContentTitle(title)
                .setContentText(artist)
                .setSubText(album)
                .setContentIntent(contentPi)
                .setOngoing(playing)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .addAction(shuffleIcon, shuffleLabel, actionIntent(ACT_SHUFFLE, 1))
                .addAction(R.drawable.ic_prev, "Previous", actionIntent(ACT_PREV, 2))
                .addAction(
                        playing ? R.drawable.ic_pause : R.drawable.ic_play,
                        playing ? "Pause" : "Play",
                        actionIntent(ACT_PLAY_PAUSE, 3))
                .addAction(R.drawable.ic_next, "Next", actionIntent(ACT_NEXT, 4))
                .addAction(repeatIcon, repeatLabel, actionIntent(ACT_REPEAT, 5))
                .setStyle(new Notification.MediaStyle()
                        .setMediaSession(mediaSession.getSessionToken())
                        .setShowActionsInCompactView(1, 2, 3));

        if (cover != null && !cover.isRecycled()) {
            nb.setLargeIcon(cover);
        }

        Notification notif = nb.build();
        try {
            if (!foregroundStarted) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    startForeground(
                            NOTIF_ID, notif, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
                } else {
                    startForeground(NOTIF_ID, notif);
                }
                foregroundStarted = true;
            } else {
                NotificationManager nm =
                        (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
                if (nm != null) {
                    nm.notify(NOTIF_ID, notif);
                }
            }
        } catch (Throwable ignored) {
        }
    }
}
