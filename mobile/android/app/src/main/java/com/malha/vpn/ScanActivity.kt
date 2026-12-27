package com.malha.vpn

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.view.Gravity
import android.view.Surface
import android.view.TextureView
import android.widget.FrameLayout
import android.widget.TextView

/** Lê o QR Code de um convite. As imagens não saem do aparelho nem são gravadas. */
class ScanActivity : Activity(), TextureView.SurfaceTextureListener {
    private lateinit var preview: TextureView
    private lateinit var note: TextView
    private val worker = HandlerThread("malha-camera").apply { start() }
    private val io by lazy { Handler(worker.looper) }
    private var camera: CameraDevice? = null
    private var reader: ImageReader? = null
    private var found = false

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        preview = TextureView(this)
        note = TextView(this).apply {
            text = Client.t("Aponte para o QR Code do convite", "Point at the invite QR code")
            setTextColor(-1)
            setBackgroundColor(0x99000000.toInt())
            setPadding(40, 40, 40, 40)
            gravity = Gravity.CENTER
        }
        setContentView(FrameLayout(this).apply {
            addView(preview)
            addView(note, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
        })
        preview.surfaceTextureListener = this
        if (!allowed()) requestPermissions(arrayOf(Manifest.permission.CAMERA), 1)
    }

    private fun allowed() = checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    override fun onRequestPermissionsResult(code: Int, p: Array<out String>, r: IntArray) {
        if (!allowed()) finish() else if (preview.isAvailable) open(preview.surfaceTexture!!)
    }

    override fun onSurfaceTextureAvailable(s: SurfaceTexture, w: Int, h: Int) { if (allowed()) open(s) }
    override fun onSurfaceTextureSizeChanged(s: SurfaceTexture, w: Int, h: Int) = Unit
    override fun onSurfaceTextureDestroyed(s: SurfaceTexture) = true.also { close() }
    override fun onSurfaceTextureUpdated(s: SurfaceTexture) = Unit

    private fun fail(e: Exception?) = runOnUiThread {
        note.text = Client.t("A câmera não abriu. ", "The camera did not open. ") + (e?.message ?: "")
    }

    @SuppressLint("MissingPermission")
    private fun open(texture: SurfaceTexture) = try {
        val m = getSystemService(CameraManager::class.java)
        val id = m.cameraIdList.firstOrNull {
            m.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK
        } ?: m.cameraIdList.first()
        val sizes = m.getCameraCharacteristics(id)[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]!!
            .getOutputSizes(ImageFormat.YUV_420_888)
        // Resolução média: basta para o código e não esquenta o aparelho.
        val size = sizes.filter { it.width <= 1280 && it.height <= 1280 }.maxByOrNull { it.width * it.height }
            ?: sizes.minByOrNull { it.width * it.height }!!
        texture.setDefaultBufferSize(size.width, size.height)
        val images = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
        reader = images
        images.setOnImageAvailableListener({ r ->
            r.acquireLatestImage()?.use { img ->
                val y = img.planes[0]
                val text = if (found) null else Core.scan(img.width, img.height, y.rowStride, y.buffer)
                if (text != null) {
                    found = true
                    runOnUiThread { setResult(RESULT_OK, Intent().putExtra("link", text)); finish() }
                }
            }
        }, io)
        m.openCamera(id, object : CameraDevice.StateCallback() {
            override fun onOpened(d: CameraDevice) {
                camera = d
                try { show(d, Surface(texture), images.surface) } catch (e: Exception) { fail(e) }
            }
            override fun onDisconnected(d: CameraDevice) = d.close()
            override fun onError(d: CameraDevice, code: Int) { d.close(); fail(null) }
        }, io)
    } catch (e: Exception) {
        fail(e)
    }

    @Suppress("DEPRECATION") // A forma nova só existe a partir do Android 9.
    private fun show(d: CameraDevice, screen: Surface, images: Surface) {
        d.createCaptureSession(listOf(screen, images), object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(s: CameraCaptureSession) {
                val r = d.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                    addTarget(screen)
                    addTarget(images)
                    set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                }
                try { s.setRepeatingRequest(r.build(), null, io) } catch (e: Exception) { fail(e) }
            }
            override fun onConfigureFailed(s: CameraCaptureSession) { fail(null) }
        }, io)
    }

    private fun close() {
        camera?.close(); camera = null
        reader?.close(); reader = null
    }

    override fun onDestroy() {
        close()
        worker.quitSafely()
        super.onDestroy()
    }
}
