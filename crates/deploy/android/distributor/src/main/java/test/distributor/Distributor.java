package test.distributor;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.util.Base64;
import android.util.Log;

/**
 * Gives whoever registers the address https://cats.test/push/android, which only the test server takes, and
 * passes on what the test says arrived there.
 */
public class Distributor extends BroadcastReceiver {
    private static final String CONNECTOR = "org.unifiedpush.android.connector.";

    @Override
    public void onReceive(Context context, Intent intent) {
        SharedPreferences kept = context.getSharedPreferences("kept", Context.MODE_PRIVATE);
        String action = intent.getAction();
        if ("org.unifiedpush.android.distributor.REGISTER".equals(action)) {
            String app = intent.getStringExtra("application");
            if (app == null && intent.getParcelableExtra("pi") instanceof android.app.PendingIntent) {
                app = ((android.app.PendingIntent) intent.getParcelableExtra("pi")).getCreatorPackage();
            }
            String token = intent.getStringExtra("token");
            kept.edit().putString("app", app).putString("token", token).apply();
            Log.i("distributor", "registered " + app);
            send(context, app, new Intent(CONNECTOR + "NEW_ENDPOINT").putExtra("token", token).putExtra("endpoint", "http://cats.test/push/android"));
        } else if ("org.unifiedpush.android.distributor.UNREGISTER".equals(action)) {
            Log.i("distributor", "unregistered");
            send(context, kept.getString("app", null), new Intent(CONNECTOR + "UNREGISTERED").putExtra("token", kept.getString("token", null)));
            kept.edit().clear().apply();
        } else if ("test.distributor.PUSH".equals(action)) {
            byte[] body = Base64.decode(intent.getStringExtra("body"), Base64.DEFAULT);
            send(context, kept.getString("app", null), new Intent(CONNECTOR + "MESSAGE")
                    .putExtra("token", kept.getString("token", null))
                    .putExtra("bytesMessage", body)
                    .putExtra("id", String.valueOf(System.nanoTime())));
        }
    }

    private static void send(Context context, String app, Intent intent) {
        if (app == null) return;
        context.sendBroadcast(intent.setPackage(app).addFlags(Intent.FLAG_INCLUDE_STOPPED_PACKAGES));
    }
}
