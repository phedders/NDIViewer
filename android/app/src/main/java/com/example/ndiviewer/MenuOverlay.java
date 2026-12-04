package com.example.ndiviewer;

import android.app.Activity;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.StateListDrawable;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.List;

/**
 * Full-screen graphical menu used by the player. It is intentionally built
 * from focusable rows so it works with both touch and an Android TV D-pad.
 */
final class MenuOverlay {
    static final class Item {
        final String title;
        final String detail;
        final Runnable action;

        Item(String title, String detail, Runnable action) {
            this.title = title;
            this.detail = detail;
            this.action = action;
        }
    }

    private final Activity activity;
    private final FrameLayout overlay;
    private final LinearLayout panel;
    private final TextView titleView;
    private final TextView subtitleView;
    private final ListView listView;
    private final RowAdapter adapter;
    private final int panelWidth;
    private final int listHeight;

    private Runnable onDismiss;

    MenuOverlay(Activity activity, FrameLayout root) {
        this.activity = activity;
        overlay = new FrameLayout(activity);
        overlay.setVisibility(View.GONE);
        overlay.setBackgroundColor(0xaa000000);
        overlay.setClickable(true);
        overlay.setFocusable(true);
        overlay.setOnClickListener(v -> hide());
        root.addView(overlay, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        panel = new LinearLayout(activity);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setPadding(Ui.dp(activity, 18), Ui.dp(activity, 16),
                Ui.dp(activity, 18), Ui.dp(activity, 14));
        panel.setBackground(Ui.rounded(Ui.PANEL, Ui.dp(activity, 14)));
        panel.setClickable(true);
        panel.setFocusable(false);

        int screenWidth = activity.getResources().getDisplayMetrics().widthPixels;
        int screenHeight = activity.getResources().getDisplayMetrics().heightPixels;
        panelWidth = Math.min(screenWidth - Ui.dp(activity, 40), Ui.dp(activity, 720));
        listHeight = Math.max(Ui.dp(activity, 220),
                Math.min(Ui.dp(activity, 420), screenHeight - Ui.dp(activity, 260)));

        FrameLayout.LayoutParams panelParams = new FrameLayout.LayoutParams(
                panelWidth, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER);
        overlay.addView(panel, panelParams);

        titleView = Ui.text(activity, "", 22, Ui.TEXT, true);
        titleView.setSingleLine(true);
        titleView.setEllipsize(android.text.TextUtils.TruncateAt.END);
        panel.addView(titleView);

        subtitleView = Ui.text(activity, "", 12, Ui.MUTED, false);
        subtitleView.setPadding(0, Ui.dp(activity, 3), 0, Ui.dp(activity, 10));
        panel.addView(subtitleView);

        listView = new ListView(activity);
        listView.setDivider(null);
        listView.setDividerHeight(0);
        listView.setPadding(0, 0, 0, 0);
        listView.setClipToPadding(false);
        listView.setBackgroundColor(Color.TRANSPARENT);
        listView.setFocusable(true);
        listView.setFocusableInTouchMode(true);
        listView.setItemsCanFocus(false);
        listView.setSelector(new ColorDrawable(Color.TRANSPARENT));
        listView.setVerticalScrollBarEnabled(false);
        StateListDrawable selector = new StateListDrawable();
        selector.addState(new int[]{android.R.attr.state_focused},
                Ui.rounded(0xff2b3a2f, Ui.dp(activity, 9)));
        selector.addState(new int[]{android.R.attr.state_pressed},
                Ui.rounded(0xff2b3a2f, Ui.dp(activity, 9)));
        listView.setSelector(selector);
        adapter = new RowAdapter();
        listView.setAdapter(adapter);
        listView.setOnItemClickListener((parent, view, position, id) -> {
            Item item = adapter.getItem(position);
            if (item == null || item.action == null) {
                return;
            }
            hide();
            item.action.run();
        });
        listView.setOnKeyListener((v, keyCode, event) -> {
            if (event.getAction() == KeyEvent.ACTION_DOWN
                    && (keyCode == KeyEvent.KEYCODE_BACK
                    || keyCode == KeyEvent.KEYCODE_MENU)) {
                hide();
                return true;
            }
            return false;
        });
        panel.addView(listView, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, listHeight));

    }

    void show(String title, String subtitle, List<Item> items, Runnable dismiss) {
        this.onDismiss = dismiss;
        titleView.setText(title);
        subtitleView.setText(subtitle == null ? "" : subtitle);
        subtitleView.setVisibility(subtitle == null || subtitle.isEmpty()
                ? View.GONE : View.VISIBLE);
        adapter.setItems(items);
        overlay.setVisibility(View.VISIBLE);
        overlay.bringToFront();
        listView.setSelection(0);
        overlay.requestFocus();
        listView.post(listView::requestFocus);
    }

    void update(String title, String subtitle, List<Item> items) {
        if (!isShowing()) {
            return;
        }
        titleView.setText(title);
        subtitleView.setText(subtitle == null ? "" : subtitle);
        subtitleView.setVisibility(subtitle == null || subtitle.isEmpty()
                ? View.GONE : View.VISIBLE);
        adapter.setItems(items);
        if (adapter.getCount() > 0 && listView.getSelectedItemPosition() < 0) {
            listView.setSelection(0);
        }
        listView.post(listView::requestFocus);
    }

    boolean isShowing() {
        return overlay.getVisibility() == View.VISIBLE;
    }

    void hide() {
        if (!isShowing()) {
            return;
        }
        overlay.setVisibility(View.GONE);
        adapter.setItems(new ArrayList<>());
        Runnable dismiss = onDismiss;
        onDismiss = null;
        if (dismiss != null) {
            dismiss.run();
        }
    }

    private final class RowAdapter extends BaseAdapter {
        private final List<Item> items = new ArrayList<>();

        void setItems(List<Item> next) {
            items.clear();
            if (next != null) {
                items.addAll(next);
            }
            notifyDataSetChanged();
        }

        @Override
        public int getCount() {
            return items.size();
        }

        @Override
        public Item getItem(int position) {
            return position >= 0 && position < items.size() ? items.get(position) : null;
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View convertView, ViewGroup parent) {
            Row row;
            if (convertView instanceof Row) {
                row = (Row) convertView;
            } else {
                row = new Row(activity);
            }
            Item item = getItem(position);
            row.bind(item, position);
            return row;
        }
    }

    private final class Row extends LinearLayout {
        private final TextView title;
        private final TextView detail;

        Row(Activity context) {
            super(context);
            setOrientation(VERTICAL);
            setPadding(Ui.dp(context, 14), Ui.dp(context, 9),
                    Ui.dp(context, 14), Ui.dp(context, 9));
            setFocusable(false);
            setClickable(false);
            title = Ui.text(context, "", 16, Ui.TEXT, true);
            detail = Ui.text(context, "", 12, Ui.MUTED, false);
            title.setSingleLine(true);
            title.setEllipsize(android.text.TextUtils.TruncateAt.END);
            detail.setSingleLine(true);
            detail.setEllipsize(android.text.TextUtils.TruncateAt.END);
            addView(title);
            addView(detail);
        }

        void bind(Item item, int position) {
            if (item == null) {
                title.setText("");
                detail.setText("");
                return;
            }
            title.setText(item.title);
            detail.setText(item.detail == null ? "" : item.detail);
            detail.setVisibility(item.detail == null || item.detail.isEmpty()
                    ? View.GONE : View.VISIBLE);
            title.setTextColor(item.action == null ? Ui.MUTED : Ui.TEXT);
        }
    }
}
