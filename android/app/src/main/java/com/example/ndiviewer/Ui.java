package com.example.ndiviewer;

import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import java.util.Locale;

/** Small programmatic-UI helpers and the shared colour palette. */
final class Ui {
    static final int BG = 0xff0b0f13;
    static final int PANEL = 0xff151c23;
    static final int PANEL_LIGHT = 0xff1d2731;
    static final int TEXT = 0xffeef3f6;
    static final int MUTED = 0xff93a1ad;
    static final int FAINT = 0xff66737e;
    static final int GREEN = 0xff5fd35f;
    static final int AMBER = 0xfff0c040;
    static final int RED = 0xffe05a4f;
    static final int ACCENT = 0xff60d060;

    private Ui() {
    }

    static int dp(Context context, float value) {
        return Math.round(value * context.getResources().getDisplayMetrics().density);
    }

    static TextView text(Context context, String value, float sizeSp, int color, boolean bold) {
        TextView view = new TextView(context);
        view.setText(value);
        view.setTextSize(sizeSp);
        view.setTextColor(color);
        if (bold) {
            view.setTypeface(view.getTypeface(), android.graphics.Typeface.BOLD);
        }
        return view;
    }

    static TextView button(Context context, String label) {
        TextView view = text(context, label, 13, TEXT, true);
        view.setGravity(Gravity.CENTER);
        view.setPadding(dp(context, 10), dp(context, 9), dp(context, 10), dp(context, 9));
        view.setBackground(rounded(PANEL, dp(context, 9)));
        view.setClickable(true);
        view.setFocusable(true);
        return view;
    }

    static GradientDrawable rounded(int color, float radiusPx) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setColor(color);
        drawable.setCornerRadius(radiusPx);
        return drawable;
    }

    static GradientDrawable circle(int color) {
        GradientDrawable drawable = new GradientDrawable();
        drawable.setShape(GradientDrawable.OVAL);
        drawable.setColor(color);
        return drawable;
    }

    static LinearLayout.LayoutParams lp(int width, int height) {
        return new LinearLayout.LayoutParams(width, height);
    }

    static LinearLayout.LayoutParams weighted(int width, int height, float weight) {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(width, height);
        params.weight = weight;
        return params;
    }

    static String relativeTime(long millis) {
        if (millis <= 0) {
            return "never";
        }
        long delta = Math.max(0, System.currentTimeMillis() - millis) / 1000;
        if (delta < 10) {
            return "just now";
        }
        if (delta < 60) {
            return delta + "s ago";
        }
        if (delta < 3600) {
            return (delta / 60) + "m ago";
        }
        if (delta < 86400) {
            return (delta / 3600) + "h ago";
        }
        return (delta / 86400) + "d ago";
    }

    static String number(double value, int decimals) {
        return String.format(Locale.US, "%." + decimals + "f", value);
    }

    static void toast(Context context, String message) {
        Toast.makeText(context, message, Toast.LENGTH_SHORT).show();
    }

    static ViewGroup.MarginLayoutParams margins(ViewGroup.MarginLayoutParams params,
                                                 int left, int top, int right, int bottom) {
        params.setMargins(left, top, right, bottom);
        return params;
    }
}
