package com.example.ndiviewer;

import android.content.Context;
import android.graphics.PixelFormat;
import android.view.SurfaceView;

/** SurfaceView that measures itself to the current NDI stream aspect ratio. */
final class AspectRatioSurfaceView extends SurfaceView {
    private float aspect = 16f / 9f;

    AspectRatioSurfaceView(Context context) {
        super(context);
        setBackgroundColor(0xff000000);
        getHolder().setFormat(PixelFormat.RGBA_8888);
        // Keep the surface below the regular app window so menus and controls
        // can be drawn over the video. setZOrderOnTop(true) would cover them.
        setZOrderOnTop(false);
    }

    void setAspectRatio(float value) {
        if (value > 0.05f && Math.abs(value - aspect) > 0.001f) {
            aspect = value;
            requestLayout();
        }
    }

    @Override
    protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
        int width = MeasureSpec.getSize(widthMeasureSpec);
        int height = MeasureSpec.getSize(heightMeasureSpec);

        if (aspect > 0.05f && width > 1 && height > 1) {
            float windowAspect = width / (float) height;
            if (windowAspect > aspect) {
                width = Math.max(1, Math.round(height * aspect));
            } else {
                height = Math.max(1, Math.round(width / aspect));
            }
        }
        setMeasuredDimension(width, height);
    }
}
