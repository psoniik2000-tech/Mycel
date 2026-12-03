package org.mycel.app

import android.content.Context
import android.graphics.Bitmap
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.effect.Presentation
import androidx.media3.transformer.Composition
import androidx.media3.transformer.DefaultEncoderFactory
import androidx.media3.transformer.EditedMediaItem
import androidx.media3.transformer.Effects
import androidx.media3.transformer.ExportException
import androidx.media3.transformer.ExportResult
import androidx.media3.transformer.Transformer
import androidx.media3.transformer.VideoEncoderSettings
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

object Video {
  /**
   * Before sending: writes a poster frame (JPEG, <= 320 px) to `poster` and re-encodes `from` into `to`
   * as H.264/AAC MP4, at most 720p and ~1.8 Mbit/s. A result that is not smaller is deleted.
   * Returns "c,W,H" (compressed, `to` kept) or "o,W,H" (send the original), W x H being the upright frame;
   * "" when no frame can be read (not a video the system understands).
   */
  @JvmStatic
  fun prepare(context: Context, from: String, to: String, poster: String): String {
    val frame = try {
      MediaMetadataRetriever().run {
        try {
          setDataSource(from)
          getFrameAtTime(0, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
        } finally {
          release()
        }
      }
    } catch (e: Exception) {
      null
    } ?: return ""
    val (w, h) = frame.width to frame.height
    val k = 320f / maxOf(w, h)
    val small = if (k < 1) Bitmap.createScaledBitmap(frame, (w * k).toInt().coerceAtLeast(1), (h * k).toInt().coerceAtLeast(1), true) else frame
    File(poster).outputStream().use { small.compress(Bitmap.CompressFormat.JPEG, 70, it) }
    val ok = try {
      transcode(context, from, to, w, h)
    } catch (e: Exception) {
      false
    }
    val out = File(to)
    if (!ok || !out.exists() || out.length() >= File(from).length()) {
      out.delete()
      return "o,$w,$h"
    }
    return "c,$w,$h"
  }

  private fun transcode(context: Context, from: String, to: String, w: Int, h: Int): Boolean {
    val thread = HandlerThread("video").apply { start() }
    val done = CountDownLatch(1)
    var ok = false
    var transformer: Transformer? = null
    try {
      val effects = if (minOf(w, h) > 720) listOf(Presentation.createForHeight(if (h > w) 720 * h / w else 720)) else listOf()
      val item = EditedMediaItem.Builder(MediaItem.fromUri(Uri.fromFile(File(from))))
        .setEffects(Effects(listOf(), effects))
        .build()
      Handler(thread.looper).post {
        try {
          transformer = Transformer.Builder(context)
            .setLooper(thread.looper)
            .setVideoMimeType(MimeTypes.VIDEO_H264)
            .setAudioMimeType(MimeTypes.AUDIO_AAC)
            .setEncoderFactory(
              DefaultEncoderFactory.Builder(context)
                .setRequestedVideoEncoderSettings(VideoEncoderSettings.Builder().setBitrate(1_800_000).build())
                .build()
            )
            .addListener(object : Transformer.Listener {
              override fun onCompleted(composition: Composition, exportResult: ExportResult) {
                ok = true
                done.countDown()
              }

              override fun onError(composition: Composition, exportResult: ExportResult, exportException: ExportException) {
                done.countDown()
              }
            })
            .build()
          transformer!!.start(item, to)
        } catch (e: Exception) {
          done.countDown()
        }
      }
      if (!done.await(15, TimeUnit.MINUTES)) {
        Handler(thread.looper).post { transformer?.cancel() }
        return false
      }
      return ok
    } finally {
      thread.quitSafely()
    }
  }
}
