using System;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text;

internal static class AtualizarMenu
{
    private static int Main(string[] args)
    {
        var launcher = new DirectoryInfo(AppDomain.CurrentDomain.BaseDirectory);
        var release = launcher.Parent;
        var versions = release == null ? null : release.Parent;
        Guid id;
        if (args.Length != 1 || !Guid.TryParseExact(args[0], "N", out id) ||
            versions == null || versions.Name != "versoes" || versions.Parent == null)
            return 1;

        string root = versions.Parent.FullName;
        string logs = Path.Combine(root, "dados", "logs", "atualizacao-" + id.ToString("N"));
        Directory.CreateDirectory(logs);
        string status = Path.Combine(logs, "estado.txt");
        try
        {
            var version = Assembly.GetExecutingAssembly().GetName().Version;
            var updater = new AtualizacaoPortavel(root, version);
            var message = updater.Verificar(true, (pct, detail) => Report(status, pct, detail));
            Report(status, 100, message);
            return 0;
        }
        catch (Exception error)
        {
            Report(status, -2, error.Message);
            return 1;
        }
    }

    private static void Report(string status, int percent, string text)
    {
        var payload = percent.ToString(CultureInfo.InvariantCulture) + "\n" + text;
        var temporary = status + ".tmp";
        try
        {
            File.WriteAllText(temporary, payload, new UTF8Encoding(false));
            if (File.Exists(status))
                File.Replace(temporary, status, null);
            else
                File.Move(temporary, status);
        }
        catch (IOException) { }
        finally { File.Delete(temporary); }
    }
}
