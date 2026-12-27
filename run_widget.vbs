Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
dir = fso.GetParentFolderName(WScript.ScriptFullName)
exePath = dir & "\target\release\tryvoga_widget.exe"
If fso.FileExists(exePath) Then
    shell.Run """" & exePath & """", 0, False
Else
    shell.Run "pythonw.exe """ & dir & "\app.py""", 0, False
End If
