package com.lukagejak.horizon;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;

/**
 * Keeps the game's process alive while the player is away: Android leaves a
 * foreground service's process alone, so coming back finds the same world.
 */
public class RekoSessionService extends Service {
    private static final String CHANNEL = "reko_session";

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        NotificationManager manager = getSystemService(NotificationManager.class);
        if (manager != null && manager.getNotificationChannel(CHANNEL) == null) {
            manager.createNotificationChannel(new NotificationChannel(
                    CHANNEL, "Game session", NotificationManager.IMPORTANCE_LOW));
        }
        Notification.Builder builder = new Notification.Builder(this, CHANNEL)
                .setContentTitle("REKO Launcher")
                .setContentText("Minecraft is running. Tap to come back.")
                .setSmallIcon(android.R.drawable.ic_media_play)
                .setOngoing(true);
        startForeground(1, builder.build());
        return START_NOT_STICKY;
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
