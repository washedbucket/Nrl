// A thin subclass of `NativeActivity` for what native code cannot do alone.
//
// - Loads the native library named by the `lib_name` meta-data.
// - Keeps a 1x1 editor view with an `InputConnection`, so the soft keyboard can type any character. Suggestions are
//   off; committed text goes to `nativeText`, editing keys to `nativeKey`.
// - `showKeyboard()`, `pickFiles()` and `exportFile(path)` are called from Rust.
// - Files picked here, or shared into the app (`SEND`, `SEND_MULTIPLE`), are copied into `filesDir/imports` with
//   cleaned names and without overwriting, then `nativeImported()` is called.

package dev.nrl;

import android.app.Activity;
import android.app.NativeActivity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;

public class NrlActivity extends NativeActivity {
    private static final int PICK = 1;
    private static final int EXPORT = 2;

    private View editor;
    private String exporting;

    private native void nativeText(String text);
    private native void nativeKey(int code);
    private native void nativeImported();

    @Override
    protected void onCreate(Bundle saved) {
        try {
            ActivityInfo info = getPackageManager().getActivityInfo(getComponentName(), PackageManager.GET_META_DATA);
            System.loadLibrary(info.metaData.getString("android.app.lib_name"));
        } catch (PackageManager.NameNotFoundException e) {
            throw new IllegalStateException(e);
        }
        super.onCreate(saved);
        editor = new View(this) {
            @Override
            public boolean onCheckIsTextEditor() {
                return true;
            }

            @Override
            public InputConnection onCreateInputConnection(EditorInfo out) {
                out.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
                out.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN;
                return connection(this);
            }
        };
        editor.setFocusable(true);
        editor.setFocusableInTouchMode(true);
        addContentView(editor, new ViewGroup.LayoutParams(1, 1));
        editor.requestFocus();
        receive(getIntent());
    }

    private InputConnection connection(View view) {
        return new BaseInputConnection(view, false) {
            private String composing = "";

            @Override
            public boolean commitText(CharSequence text, int position) {
                composing = "";
                nativeText(text.toString());
                return true;
            }

            @Override
            public boolean setComposingText(CharSequence text, int position) {
                composing = text.toString();
                return true;
            }

            @Override
            public boolean finishComposingText() {
                if (!composing.isEmpty()) {
                    nativeText(composing);
                    composing = "";
                }
                return true;
            }

            @Override
            public boolean deleteSurroundingText(int before, int after) {
                for (int i = 0; i < before; i++) {
                    nativeKey(KeyEvent.KEYCODE_DEL);
                }
                return true;
            }

            @Override
            public boolean performEditorAction(int action) {
                nativeKey(KeyEvent.KEYCODE_ENTER);
                return true;
            }

            @Override
            public boolean sendKeyEvent(KeyEvent event) {
                if (event.getAction() != KeyEvent.ACTION_DOWN) {
                    return true;
                }
                int unicode = event.getUnicodeChar();
                if (unicode >= 32) {
                    nativeText(new String(Character.toChars(unicode)));
                } else {
                    nativeKey(event.getKeyCode());
                }
                return true;
            }
        };
    }

    public void showKeyboard() {
        runOnUiThread(() -> {
            editor.requestFocus();
            InputMethodManager input = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            input.showSoftInput(editor, 0);
        });
    }

    public void pickFiles() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*");
            intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
            startActivityForResult(intent, PICK);
        });
    }

    public void exportFile(String path) {
        runOnUiThread(() -> {
            exporting = path;
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("application/octet-stream");
            intent.putExtra(Intent.EXTRA_TITLE, new File(path).getName());
            startActivityForResult(intent, EXPORT);
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (result != Activity.RESULT_OK || data == null) {
            return;
        }
        if (request == EXPORT && data.getData() != null) {
            String from = exporting;
            Uri to = data.getData();
            new Thread(() -> {
                try (InputStream in = new FileInputStream(from); OutputStream out = getContentResolver().openOutputStream(to)) {
                    copy(in, out);
                } catch (IOException | SecurityException e) {
                    android.util.Log.w("nrl", "export failed", e);
                }
            }).start();
            return;
        }
        if (request == PICK) {
            ArrayList<Uri> uris = new ArrayList<>();
            if (data.getClipData() != null) {
                for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                    uris.add(data.getClipData().getItemAt(i).getUri());
                }
            } else if (data.getData() != null) {
                uris.add(data.getData());
            }
            store(uris);
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        receive(intent);
    }

    @SuppressWarnings("deprecation")
    private void receive(Intent intent) {
        ArrayList<Uri> uris = new ArrayList<>();
        if (Intent.ACTION_SEND.equals(intent.getAction())) {
            Uri uri = intent.getParcelableExtra(Intent.EXTRA_STREAM);
            if (uri != null) {
                uris.add(uri);
            }
        } else if (Intent.ACTION_SEND_MULTIPLE.equals(intent.getAction())) {
            ArrayList<Uri> many = intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
            if (many != null) {
                uris.addAll(many);
            }
        }
        store(uris);
    }

    private void store(ArrayList<Uri> uris) {
        if (uris.isEmpty()) {
            return;
        }
        new Thread(() -> {
            File folder = new File(getFilesDir(), "imports");
            folder.mkdirs();
            for (Uri uri : uris) {
                if (!"content".equals(uri.getScheme())) {
                    continue;
                }
                File target = free(folder, name(uri));
                try (InputStream in = getContentResolver().openInputStream(uri); OutputStream out = new FileOutputStream(target)) {
                    copy(in, out);
                } catch (IOException | SecurityException e) {
                    target.delete();
                }
            }
            nativeImported();
        }).start();
    }

    private String name(Uri uri) {
        String name = null;
        try (Cursor cursor = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                name = cursor.getString(0);
            }
        } catch (RuntimeException e) {
            android.util.Log.w("nrl", "no display name", e);
        }
        name = name == null ? "file" : name.replaceAll("[/\\\\\\x00]", "_").replaceFirst("^\\.+", "");
        return name.isEmpty() ? "file" : name.length() > 120 ? name.substring(name.length() - 120) : name;
    }

    private static File free(File folder, String name) {
        File target = new File(folder, name);
        for (int i = 2; target.exists(); i++) {
            target = new File(folder, i + "-" + name);
        }
        return target;
    }

    private static void copy(InputStream in, OutputStream out) throws IOException {
        byte[] buffer = new byte[65536];
        for (int read = in.read(buffer); read > 0; read = in.read(buffer)) {
            out.write(buffer, 0, read);
        }
    }
}
