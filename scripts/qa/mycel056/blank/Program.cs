using Microsoft.Web.WebView2.WinForms;
using Microsoft.Web.WebView2.Core;
using System.Drawing;
using System.IO;
using System.Windows.Forms;

internal static class Program
{
    private static int ClientDimension(string key, int fallback)
    {
        if (int.TryParse(System.Environment.GetEnvironmentVariable(key), out var n) && n >= 350 && n <= 2400)
            return n;
        return fallback;
    }

    [System.STAThread]
    private static void Main()
    {
        Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
        using var form = new Form { Text = "QA empty WebView2", ClientSize = new Size(ClientDimension("MYCEL_QA_BLANK_WIDTH",1100), ClientDimension("MYCEL_QA_BLANK_HEIGHT",720)) };
        using var view = new WebView2 { Dock = DockStyle.Fill };
        form.Controls.Add(view);
        string result = System.Environment.GetEnvironmentVariable("MYCEL_QA_BLANK_READY") ?? "";
        form.Shown += async (_, _) =>
        {
            try
            {
                var data = System.Environment.GetEnvironmentVariable("WEBVIEW2_USER_DATA_FOLDER");
                var flags = System.Environment.GetEnvironmentVariable("MYCEL_QA_WEBVIEW_OPTIONS");
                var options = new CoreWebView2EnvironmentOptions(flags ?? "");
                var env = await CoreWebView2Environment.CreateAsync(null, data, options);
                await view.EnsureCoreWebView2Async(env);
                view.CoreWebView2.NavigationCompleted += (_, _) =>
                {
                    if (result.Length != 0) File.WriteAllText(result, "initialized " + env.BrowserVersionString);
                };
                view.CoreWebView2.NavigateToString("<!doctype html><title>Empty native WebView2</title>");
            }
            catch (System.Exception ex)
            {
                if (result.Length != 0) File.WriteAllText(result, $"initialization HRESULT 0x{ex.HResult:x8}");
                form.Close();
            }
        };
        Application.Run(form);
    }
}
